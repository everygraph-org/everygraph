// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Parquet files for the tests: edge tables written by arrow-rs's writer, with the
//! writer's options drawn by a test, and small files made byte by byte, whose headers
//! may declare anything.

use std::sync::Arc;

use everygraph_core::{Memory, MemoryKind, MemorySource, widen};
use everygraph_ingest::build::BuildError;
use everygraph_ingest::parquet::{Files, ParquetError, ParquetOptions, ParquetTable, Summary};
use everygraph_ingest::table::{EdgeTable, Edges, Say};
use parquet::basic::{
    Compression, Encoding, GzipLevel, LogicalType, Repetition, Type as PhysicalType,
};
use parquet::column::writer::ColumnWriter;
use parquet::data_type::{ByteArray, FixedLenByteArray, Int96};
use parquet::file::metadata::{ParquetMetaDataReader, ParquetMetaDataWriter};
use parquet::file::properties::{WriterProperties, WriterVersion};
use parquet::file::writer::SerializedFileWriter;
use parquet::schema::parser::parse_message_type;
use parquet::schema::types::{ColumnPath, Type};

/// Files that a test holds in memory.
pub type InMemory = Vec<MemorySource<Vec<u8>>>;

/// The table of the file `bytes`, in no budget.
pub fn open(
    bytes: Vec<u8>,
    options: &ParquetOptions,
) -> Result<ParquetTable<InMemory>, ParquetError> {
    ParquetTable::open(
        vec![MemorySource::new(bytes)],
        options,
        &Memory::unlimited(),
    )
}

/// Reads every block of `table`, the last one first, in one set of buffers that `memory` holds,
/// and calls `each` with its batches and its position.
pub fn read_blocks<F: Files>(
    table: &ParquetTable<F>,
    memory: &Memory,
    mut each: impl FnMut(usize, &Edges<'_>),
) -> Result<Summary, ParquetError> {
    let blocks = table.blocks().unwrap();
    let sizes = table.block_sizes();
    let bytes = sizes.memory + sizes.problems + widen(blocks) * (sizes.tally + sizes.problems);
    let _held = memory.reserve("a block", MemoryKind::Anonymous, bytes)?;
    let mut buffers = table.buffers(memory);
    let mut tallies = Vec::with_capacity(blocks);
    for block in (0..blocks).rev() {
        let read = table.read_block(block, &mut buffers, Say::All(None), |edges| {
            each(block, &edges);
            Ok::<_, BuildError>(())
        });
        tallies.push(read.map_err(|e| match e {
            BuildError::Parquet(e) => e,
            BuildError::InputChanged => ParquetError::Changed,
            e => panic!("{e}"),
        })?);
    }
    tallies.reverse();
    table.summary(tallies)
}

/// The id columns of a table.
#[derive(Clone, Debug)]
pub enum Ids {
    /// Signed 64-bit integers.
    Int64(Vec<Option<i64>>, Vec<Option<i64>>),
    /// Unsigned 32-bit integers.
    UInt32(Vec<Option<u32>>, Vec<Option<u32>>),
    /// Strings.
    Strings(Vec<Option<Vec<u8>>>, Vec<Option<Vec<u8>>>),
    /// UUIDs, of 16 bytes each.
    Uuids(Vec<Option<u128>>, Vec<Option<u128>>),
}

/// A UUID in its usual form.
pub fn uuid_text(id: u128) -> String {
    let hex = format!("{id:032x}");
    let parts = [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ];
    parts.join("-")
}

/// How a time column is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeType {
    /// `TIMESTAMP(MILLIS)`, `TIMESTAMP(MICROS)`, `TIMESTAMP(NANOS)`.
    Millis,
    Micros,
    Nanos,
    /// `DATE`, days in an `INT32`.
    Date,
    /// A plain `INT64`, read as seconds.
    Seconds,
}

/// An edge table: ids, and optional weight and time columns, and the types of the two ends.
#[derive(Clone, Debug)]
pub struct Table {
    pub ids: Ids,
    pub weight: Option<Vec<Option<f64>>>,
    pub time: Option<(TimeType, Vec<Option<i64>>)>,
    pub types: Option<[Vec<Option<Vec<u8>>>; 2]>,
    /// Whether the columns are `optional` (they hold nulls) or `required`.
    pub optional: bool,
}

/// How a table is written.
#[derive(Clone, Debug)]
pub struct Writing {
    pub compression: Compression,
    pub v2: bool,
    pub dictionary: bool,
    /// The fallback encoding of each column, when it has one other than `PLAIN`.
    pub delta: bool,
    pub split: bool,
    pub rows_per_page: usize,
    pub rows_per_group: usize,
    /// The writer's limits on the bytes of a data page and of a dictionary, past which
    /// it starts a page or falls back to the plain encoding (its defaults: 1 MiB each).
    pub page_bytes: usize,
    pub dictionary_bytes: usize,
}

impl Default for Writing {
    fn default() -> Self {
        Self {
            compression: Compression::UNCOMPRESSED,
            v2: false,
            dictionary: false,
            delta: false,
            split: false,
            rows_per_page: 1 << 20,
            rows_per_group: 1 << 20,
            page_bytes: 1 << 20,
            dictionary_bytes: 1 << 20,
        }
    }
}

impl Ids {
    /// Those of `rows`.
    fn of(&self, rows: std::ops::Range<usize>) -> Self {
        match self {
            Self::Int64(s, d) => Self::Int64(s[rows.clone()].to_vec(), d[rows].to_vec()),
            Self::UInt32(s, d) => Self::UInt32(s[rows.clone()].to_vec(), d[rows].to_vec()),
            Self::Strings(s, d) => Self::Strings(s[rows.clone()].to_vec(), d[rows].to_vec()),
            Self::Uuids(s, d) => Self::Uuids(s[rows.clone()].to_vec(), d[rows].to_vec()),
        }
    }
}

impl Table {
    /// The table of its rows `rows`.
    pub fn of(&self, rows: std::ops::Range<usize>) -> Self {
        Self {
            ids: self.ids.of(rows.clone()),
            weight: self.weight.as_ref().map(|w| w[rows.clone()].to_vec()),
            time: (self.time.as_ref()).map(|(ty, t)| (*ty, t[rows.clone()].to_vec())),
            types: (self.types.as_ref())
                .map(|types| types.each_ref().map(|names| names[rows.clone()].to_vec())),
            optional: self.optional,
        }
    }

    pub fn rows(&self) -> usize {
        match &self.ids {
            Ids::Int64(s, _) => s.len(),
            Ids::UInt32(s, _) => s.len(),
            Ids::Strings(s, _) => s.len(),
            Ids::Uuids(s, _) => s.len(),
        }
    }

    fn schema(&self) -> String {
        let rep = if self.optional {
            "optional"
        } else {
            "required"
        };
        let ids = match self.ids {
            Ids::Int64(..) => ("int64", ""),
            Ids::UInt32(..) => ("int32", " (INTEGER(32,false))"),
            Ids::Strings(..) => ("binary", " (STRING)"),
            Ids::Uuids(..) => ("fixed_len_byte_array(16)", " (UUID)"),
        };
        let mut s = format!(
            "message t {{ {rep} {0} src{1}; {rep} {0} dst{1};",
            ids.0, ids.1
        );
        if self.weight.is_some() {
            s += &format!(" {rep} double w;");
        }
        if let Some((t, _)) = &self.time {
            let (ty, logical) = match t {
                TimeType::Millis => ("int64", " (TIMESTAMP(MILLIS,true))"),
                TimeType::Micros => ("int64", " (TIMESTAMP(MICROS,true))"),
                TimeType::Nanos => ("int64", " (TIMESTAMP(NANOS,true))"),
                TimeType::Date => ("int32", " (DATE)"),
                TimeType::Seconds => ("int64", ""),
            };
            s += &format!(" {rep} {ty} t{logical};");
        }
        if self.types.is_some() {
            s += &format!(" {rep} binary k (STRING); {rep} binary l (STRING);");
        }
        s + " }"
    }

    /// The table as a Parquet file, written as `w` says.
    pub fn write(&self, w: &Writing) -> Vec<u8> {
        let schema = Arc::new(parse_message_type(&self.schema()).unwrap());
        let version = if w.v2 {
            WriterVersion::PARQUET_2_0
        } else {
            WriterVersion::PARQUET_1_0
        };
        // The writer looks at the size of a page after each batch: after each value, two columns
        // of small pages end theirs at different rows.
        let batch = if w.page_bytes < 1 << 20 {
            1
        } else {
            w.rows_per_page.min(1024)
        };
        let mut props = WriterProperties::builder()
            .set_compression(w.compression)
            .set_writer_version(version)
            .set_dictionary_enabled(w.dictionary)
            .set_data_page_row_count_limit(w.rows_per_page)
            .set_data_page_size_limit(w.page_bytes)
            .set_dictionary_page_size_limit(w.dictionary_bytes)
            .set_write_batch_size(batch)
            .set_max_row_group_row_count(Some(w.rows_per_group));
        let path = |name: &str| ColumnPath::new(vec![name.to_owned()]);
        if w.delta {
            let id = match self.ids {
                Ids::Strings(..) | Ids::Uuids(..) => Encoding::DELTA_BYTE_ARRAY,
                _ => Encoding::DELTA_BINARY_PACKED,
            };
            props = props
                .set_column_encoding(path("src"), id)
                .set_column_encoding(path("t"), Encoding::DELTA_BINARY_PACKED)
                .set_column_encoding(path("k"), Encoding::DELTA_LENGTH_BYTE_ARRAY);
            if !matches!(self.ids, Ids::Strings(..)) {
                props = props.set_column_encoding(path("dst"), Encoding::BYTE_STREAM_SPLIT);
            }
        }
        if w.split {
            props = props.set_column_encoding(path("w"), Encoding::BYTE_STREAM_SPLIT);
        }
        let mut writer =
            SerializedFileWriter::new(Vec::new(), schema, Arc::new(props.build())).unwrap();
        let n = self.rows();
        let mut start = 0;
        while start < n || (n == 0 && start == 0) {
            let end = (start + w.rows_per_group).min(n);
            let mut group = writer.next_row_group().unwrap();
            let mut column = 0;
            while let Some(mut col) = group.next_column().unwrap() {
                self.write_column(column, start..end, col.untyped());
                col.close().unwrap();
                column += 1;
            }
            group.close().unwrap();
            if n == 0 {
                break;
            }
            start = end;
        }
        writer.into_inner().unwrap()
    }

    fn write_column(
        &self,
        column: usize,
        rows: std::ops::Range<usize>,
        writer: &mut ColumnWriter<'_>,
    ) {
        fn split<T: Clone>(values: &[Option<T>]) -> (Vec<T>, Vec<i16>) {
            let present = values.iter().flatten().cloned().collect();
            let levels = values.iter().map(|v| i16::from(v.is_some())).collect();
            (present, levels)
        }
        fn bytes(v: Vec<Vec<u8>>) -> Vec<ByteArray> {
            v.into_iter().map(ByteArray::from).collect()
        }
        let mut names = vec!["src", "dst"];
        names.extend(self.weight.as_ref().map(|_| "w"));
        names.extend(self.time.as_ref().map(|_| "t"));
        names.extend(self.types.iter().flat_map(|_| ["k", "l"]));
        let r = rows;
        /// The values present of a column, and its definition levels.
        type Values<T> = Option<(Vec<T>, Vec<i16>)>;
        let (write_i64, write_i32, write_f64, write_bytes): (
            Values<i64>,
            Values<i32>,
            Values<f64>,
            Values<ByteArray>,
        ) = match (names[column], &self.ids) {
            (id @ ("src" | "dst"), ids) => {
                let which = usize::from(id == "dst");
                match ids {
                    Ids::Int64(s, d) => (Some(split(&[s, d][which][r])), None, None, None),
                    Ids::UInt32(s, d) => {
                        let (v, l) = split(&[s, d][which][r]);
                        (
                            None,
                            Some((v.into_iter().map(u32::cast_signed).collect(), l)),
                            None,
                            None,
                        )
                    }
                    Ids::Strings(s, d) => {
                        let (v, l) = split(&[s, d][which][r]);
                        (None, None, None, Some((bytes(v), l)))
                    }
                    Ids::Uuids(s, d) => {
                        let (v, l) = split(&[s, d][which][r]);
                        let v = v.into_iter().map(|id| id.to_be_bytes().to_vec());
                        (None, None, None, Some((bytes(v.collect()), l)))
                    }
                }
            }
            ("w", _) => (
                None,
                None,
                Some(split(&self.weight.as_ref().unwrap()[r])),
                None,
            ),
            ("t", _) => {
                let (ty, values) = self.time.as_ref().unwrap();
                let (v, l) = split(&values[r]);
                if *ty == TimeType::Date {
                    let v = v.into_iter().map(|d| i32::try_from(d).unwrap()).collect();
                    (None, Some((v, l)), None, None)
                } else {
                    (Some((v, l)), None, None, None)
                }
            }
            (name, _) => {
                let end = usize::from(name == "l");
                let (v, l) = split(&self.types.as_ref().unwrap()[end][r]);
                (None, None, None, Some((bytes(v), l)))
            }
        };
        let optional = self.optional;
        match writer {
            ColumnWriter::Int64ColumnWriter(w) => {
                let (v, l) = write_i64.unwrap();
                w.write_batch(&v, optional.then_some(&l[..]), None).unwrap();
            }
            ColumnWriter::Int32ColumnWriter(w) => {
                let (v, l) = write_i32.unwrap();
                w.write_batch(&v, optional.then_some(&l[..]), None).unwrap();
            }
            ColumnWriter::DoubleColumnWriter(w) => {
                let (v, l) = write_f64.unwrap();
                w.write_batch(&v, optional.then_some(&l[..]), None).unwrap();
            }
            ColumnWriter::ByteArrayColumnWriter(w) => {
                let (v, l) = write_bytes.unwrap();
                w.write_batch(&v, optional.then_some(&l[..]), None).unwrap();
            }
            ColumnWriter::FixedLenByteArrayColumnWriter(w) => {
                let (v, l) = write_bytes.unwrap();
                let v: Vec<FixedLenByteArray> =
                    v.into_iter().map(FixedLenByteArray::from).collect();
                w.write_batch(&v, optional.then_some(&l[..]), None).unwrap();
            }
            _ => unreachable!("the schema's types"),
        }
    }
}

/// The values of one required column.
pub enum Values {
    Int64(Vec<i64>),
    Int32(Vec<i32>),
    Float(Vec<f32>),
    Double(Vec<f64>),
    /// Each value as the three little-endian words of an `INT96`.
    Int96(Vec<[u32; 3]>),
    Bytes(Vec<Vec<u8>>),
}

/// A file whose schema is the message `schema`, of required columns: one row group of
/// `columns`, in their order, or no row group when there is no column.
pub fn columns(schema: &str, columns: &[Values]) -> Vec<u8> {
    in_groups(schema, columns, usize::from(!columns.is_empty()))
}

/// That of [`columns`], with `groups` row groups of them.
pub fn in_groups(schema: &str, columns: &[Values], groups: usize) -> Vec<u8> {
    written(parse_message_type(schema).unwrap(), columns, groups)
}

fn written(schema: Type, columns: &[Values], groups: usize) -> Vec<u8> {
    let props = Arc::new(WriterProperties::builder().build());
    let mut writer = SerializedFileWriter::new(Vec::new(), Arc::new(schema), props).unwrap();
    for _ in 0..groups {
        let mut group = writer.next_row_group().unwrap();
        for values in columns {
            let mut col = group.next_column().unwrap().unwrap();
            match (col.untyped(), values) {
                (ColumnWriter::Int64ColumnWriter(w), Values::Int64(v)) => {
                    w.write_batch(v, None, None).unwrap();
                }
                (ColumnWriter::Int32ColumnWriter(w), Values::Int32(v)) => {
                    w.write_batch(v, None, None).unwrap();
                }
                (ColumnWriter::FloatColumnWriter(w), Values::Float(v)) => {
                    w.write_batch(v, None, None).unwrap();
                }
                (ColumnWriter::DoubleColumnWriter(w), Values::Double(v)) => {
                    w.write_batch(v, None, None).unwrap();
                }
                (ColumnWriter::Int96ColumnWriter(w), Values::Int96(v)) => {
                    let v: Vec<Int96> = v
                        .iter()
                        .map(|&[a, b, c]| Int96::from(vec![a, b, c]))
                        .collect();
                    w.write_batch(&v, None, None).unwrap();
                }
                (ColumnWriter::ByteArrayColumnWriter(w), Values::Bytes(v)) => {
                    let v: Vec<ByteArray> = v.iter().map(|b| b.clone().into()).collect();
                    w.write_batch(&v, None, None).unwrap();
                }
                _ => panic!("a column of another type than the schema's"),
            }
            col.close().unwrap();
        }
        group.close().unwrap();
    }
    writer.into_inner().unwrap()
}

/// A file of no rows whose schema is the message `schema`.
pub fn empty(schema: &str) -> Vec<u8> {
    columns(schema, &[])
}

/// A file of no rows whose required columns have these names, of any text, and these types.
pub fn empty_of(columns: &[(&str, PhysicalType, Option<LogicalType>)]) -> Vec<u8> {
    written(schema_of(columns), &[], 0)
}

/// A file of one row, whose columns have these names, of any text, and these integers.
pub fn integers(columns: &[(&str, i64)]) -> Vec<u8> {
    let typed = columns
        .iter()
        .map(|&(name, _)| (name, PhysicalType::INT64, None));
    let row = columns.iter().map(|&(_, value)| Values::Int64(vec![value]));
    written(
        schema_of(&typed.collect::<Vec<_>>()),
        &row.collect::<Vec<_>>(),
        1,
    )
}

fn schema_of(columns: &[(&str, PhysicalType, Option<LogicalType>)]) -> Type {
    let field = |(name, physical, logical): &(&str, PhysicalType, Option<LogicalType>)| {
        let field = Type::primitive_type_builder(name, *physical)
            .with_repetition(Repetition::REQUIRED)
            .with_logical_type(logical.clone());
        Arc::new(field.build().unwrap())
    };
    let fields = columns.iter().map(field).collect();
    let schema = Type::group_type_builder("m").with_fields(fields);
    schema.build().unwrap()
}

/// A gzip level for [`Writing::compression`].
pub fn gzip() -> Compression {
    Compression::GZIP(GzipLevel::default())
}

/// A file of one row, whose `count` columns are integers with the names `name` and a number.
pub fn wide(count: i32, name: &str) -> Vec<u8> {
    let fields: String = (0..count)
        .map(|i| format!("required int32 {name}{i}; "))
        .collect();
    let row: Vec<_> = (0..count).map(|i| Values::Int32(vec![i])).collect();
    columns(&format!("message m {{ {fields} }}"), &row)
}

/// `file`, whose footer declares `bytes` for the pages of each column chunk once they are
/// decompressed.
pub fn declaring(mut file: Vec<u8>, bytes: i64) -> Vec<u8> {
    let end = file.len() - 8;
    let footer: [u8; 4] = file[end..][..4].try_into().unwrap();
    let start = end - u32::from_le_bytes(footer) as usize;
    let metadata = ParquetMetaDataReader::decode_metadata(&file[start..end]).unwrap();
    let declared = metadata.row_groups().iter().map(|group| {
        let columns = group.columns().iter().map(|column| {
            let column = column.clone().into_builder();
            column.set_total_uncompressed_size(bytes).build().unwrap()
        });
        let group = group.clone().into_builder();
        let group = group.set_column_metadata(columns.collect());
        group.build().unwrap()
    });
    let declared = declared.collect();
    let metadata = metadata.into_builder().set_row_groups(declared).build();
    file.truncate(start);
    let writer = ParquetMetaDataWriter::new(&mut file, &metadata);
    writer.finish().unwrap();
    file
}

/// The Thrift compact protocol, written.
#[derive(Default)]
pub struct Compact {
    pub bytes: Vec<u8>,
    last: Vec<i16>,
}

impl Compact {
    fn varint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.bytes.push(u8::try_from(v & 0x7f).unwrap() | 0x80);
            v >>= 7;
        }
        self.bytes.push(u8::try_from(v).unwrap());
    }

    pub fn field(&mut self, id: i16, ty: u8) -> &mut Self {
        let last = self.last.last_mut().expect("inside a structure");
        let delta = id - *last;
        *last = id;
        if (1..=15).contains(&delta) {
            self.bytes.push((u8::try_from(delta).unwrap() << 4) | ty);
        } else {
            self.bytes.push(ty);
            self.varint(u64::from(((id << 1) ^ (id >> 15)).cast_unsigned()));
        }
        self
    }

    pub fn i64(&mut self, id: i16, v: i64) -> &mut Self {
        self.field(id, 6);
        self.varint(((v << 1) ^ (v >> 63)).cast_unsigned());
        self
    }

    pub fn i32(&mut self, id: i16, v: i32) -> &mut Self {
        self.field(id, 5);
        self.varint(u64::from(((v << 1) ^ (v >> 31)).cast_unsigned()));
        self
    }

    pub fn binary(&mut self, id: i16, v: &[u8]) -> &mut Self {
        self.field(id, 8);
        self.varint(u64::try_from(v.len()).unwrap());
        self.bytes.extend_from_slice(v);
        self
    }

    /// Starts a list of `len` elements of type `ty`, as field `id`.
    pub fn list(&mut self, id: i16, ty: u8, len: u64) -> &mut Self {
        self.field(id, 9);
        if len < 15 {
            self.bytes.push((u8::try_from(len).unwrap() << 4) | ty);
        } else {
            self.bytes.push(0xf0 | ty);
            self.varint(len);
        }
        self
    }

    /// An `i32` element of a list.
    pub fn element_i32(&mut self, v: i32) -> &mut Self {
        self.varint(u64::from(((v << 1) ^ (v >> 31)).cast_unsigned()));
        self
    }

    pub fn element_binary(&mut self, v: &[u8]) -> &mut Self {
        self.varint(u64::try_from(v.len()).unwrap());
        self.bytes.extend_from_slice(v);
        self
    }

    /// Starts a structure: field `id`, or with `None` the top level or a list element.
    pub fn begin(&mut self, id: Option<i16>) -> &mut Self {
        if let Some(id) = id {
            self.field(id, 12);
        }
        self.last.push(0);
        self
    }

    pub fn end(&mut self) -> &mut Self {
        self.bytes.push(0);
        self.last.pop();
        self
    }
}

/// A file made byte by byte: required columns of one type (`INT64` unless said
/// otherwise), each of one data page in the plain encoding, the same in each. Its fields
/// may declare anything.
#[derive(Clone, Debug)]
pub struct Crafted {
    pub rows: i64,
    /// The column's physical type (`Type`: 2 `INT64`, 6 `BYTE_ARRAY`, 7
    /// `FIXED_LEN_BYTE_ARRAY`), its length and its converted type, if any.
    pub physical: i32,
    pub type_length: Option<i32>,
    pub converted: Option<i32>,
    /// The data page's encoding, if not the plain one (or `RLE_DICTIONARY` after a
    /// dictionary).
    pub encoding: Option<i32>,
    /// Bytes of an unknown field in the data page's header.
    pub header_padding: usize,
    /// `CompressionCodec`: 0 uncompressed, 1 Snappy, 2 gzip, 6 zstd.
    pub codec: i32,
    /// The page's bytes, as stored.
    pub page: Vec<u8>,
    pub declared_uncompressed: i32,
    pub declared_compressed: i32,
    pub values: i32,
    /// The nulls that a data page of version 2 declares; `None` for a page of version 1.
    pub nulls: Option<i32>,
    /// A dictionary page before the data page: its stored bytes and its count.
    pub dictionary: Option<(Vec<u8>, i32)>,
    /// The footer's length as the file states it, if not its real length.
    pub footer_len: Option<u32>,
    /// The number of row groups the footer's list declares, if not `groups`.
    pub declared_groups: Option<u64>,
    /// Whether the footer has a list of row groups.
    pub group_list: bool,
    /// The rows that the footer declares, for those of its row groups.
    pub footer_rows: fn(i64) -> Option<i64>,
    /// Row groups in the footer, each of the same column chunks.
    pub groups: usize,
    /// Columns `a`, `b`, …, each of a chunk of the same pages, but for the last `null_columns` of
    /// them: these are optional, each one page of nulls, a run of some bytes.
    pub columns: usize,
    pub null_columns: usize,
    /// Groups around the last column, one inside the other.
    pub levels: usize,
}

impl Crafted {
    /// A valid file of the values `values`.
    pub fn of(values: &[i64]) -> Self {
        let page: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let len = i32::try_from(page.len()).unwrap();
        Self {
            rows: i64::try_from(values.len()).unwrap(),
            physical: 2,
            type_length: None,
            converted: None,
            encoding: None,
            header_padding: 0,
            codec: 0,
            page,
            declared_uncompressed: len,
            declared_compressed: len,
            values: i32::try_from(values.len()).unwrap(),
            nulls: None,
            dictionary: None,
            footer_len: None,
            declared_groups: None,
            group_list: true,
            footer_rows: Some,
            groups: 1,
            columns: 2,
            null_columns: 0,
            levels: 0,
        }
    }

    /// A file of a `BYTE_ARRAY` column whose one data page holds `page`: `values`
    /// values in `encoding`.
    pub fn strings(page: Vec<u8>, values: u32, encoding: i32) -> Self {
        let len = i32::try_from(page.len()).unwrap();
        Self {
            rows: i64::from(values),
            physical: 6,
            encoding: Some(encoding),
            page,
            declared_uncompressed: len,
            declared_compressed: len,
            values: i32::try_from(values).unwrap(),
            ..Self::of(&[])
        }
    }

    /// A file of `rows` rows whose columns have the one value `value`: a dictionary of it, and
    /// a run of its position in some bytes.
    pub fn constant(value: i64, rows: i32) -> Self {
        let mut run = Compact::default();
        run.bytes.push(0);
        run.varint(u64::try_from(rows).unwrap() << 1);
        let len = i32::try_from(run.bytes.len()).unwrap();
        Self {
            rows: rows.into(),
            values: rows,
            page: run.bytes,
            declared_uncompressed: len,
            declared_compressed: len,
            dictionary: Some((value.to_le_bytes().to_vec(), 1)),
            ..Self::of(&[])
        }
    }

    /// The header of a data page of version 2 whose definition levels take `levels` bytes, and
    /// whose `values` values are in `encoding`, `nulls` of them null.
    fn v2_header(
        sizes: (i32, i32),
        (values, nulls): (i32, i32),
        encoding: i32,
        levels: i32,
    ) -> Vec<u8> {
        let mut c = Compact::default();
        c.begin(None).i32(1, 3).i32(2, sizes.0).i32(3, sizes.1);
        c.begin(Some(8)).i32(1, values).i32(2, nulls).i32(3, values);
        c.i32(4, encoding).i32(5, levels).i32(6, 0).end().end();
        c.bytes
    }

    /// A data page of nulls alone.
    fn null_page(&self) -> Vec<u8> {
        let mut levels = Compact::default();
        levels.varint(u64::try_from(self.values).unwrap() << 1);
        levels.bytes.push(0);
        let len = i32::try_from(levels.bytes.len()).unwrap();
        let mut page = Self::v2_header((len, len), (self.values, self.values), 0, len);
        page.extend(levels.bytes);
        page
    }

    /// A page header of type `kind` (0 data, 2 dictionary), values in `encoding`, with
    /// an unknown field of `padding` bytes.
    fn page_header(
        kind: i32,
        sizes: (i32, i32),
        values: i32,
        encoding: i32,
        padding: usize,
    ) -> Vec<u8> {
        let mut c = Compact::default();
        c.begin(None).i32(1, kind).i32(2, sizes.0).i32(3, sizes.1);
        if kind == 2 {
            c.begin(Some(7)).i32(1, values).i32(2, encoding).end();
        } else {
            c.begin(Some(5))
                .i32(1, values)
                .i32(2, encoding)
                .i32(3, 3)
                .i32(4, 3)
                .end();
        }
        if padding > 0 {
            c.binary(15, &vec![0; padding]);
        }
        c.end();
        c.bytes
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut out = b"PAR1".to_vec();
        // Each column's chunk: where it starts, its data page, its dictionary page, its bytes.
        let mut chunks = Vec::new();
        for column in 0..self.columns {
            if column >= self.columns - self.null_columns {
                let at = i64::try_from(out.len()).unwrap();
                out.extend(self.null_page());
                chunks.push((at, at, None, i64::try_from(out.len()).unwrap() - at));
                continue;
            }
            let dictionary_offset = self.dictionary.as_ref().map(|(page, values)| {
                let at = i64::try_from(out.len()).unwrap();
                let len = i32::try_from(page.len()).unwrap();
                out.extend(Self::page_header(2, (len, len), *values, 0, 0));
                out.extend_from_slice(page);
                at
            });
            let data_offset = i64::try_from(out.len()).unwrap();
            // A data page after a dictionary refers to it (`RLE_DICTIONARY`).
            let encoding = self
                .encoding
                .unwrap_or(if self.dictionary.is_some() { 8 } else { 0 });
            let sizes = (self.declared_uncompressed, self.declared_compressed);
            let header = match self.nulls {
                Some(nulls) => Self::v2_header(sizes, (self.values, nulls), encoding, 0),
                None => Self::page_header(0, sizes, self.values, encoding, self.header_padding),
            };
            out.extend_from_slice(&header);
            out.extend_from_slice(&self.page);
            let start = dictionary_offset.unwrap_or(data_offset);
            chunks.push((
                start,
                data_offset,
                dictionary_offset,
                i64::try_from(out.len()).unwrap() - start,
            ));
        }
        let all = i64::try_from(out.len()).unwrap() - 4;
        let names: Vec<[u8; 1]> = (0..self.columns)
            .map(|i| [b'a' + u8::try_from(i).unwrap()])
            .collect();

        let mut c = Compact::default();
        c.begin(None).i32(1, 1);
        let elements = 1 + self.columns + self.levels;
        c.list(2, 12, u64::try_from(elements).unwrap());
        c.begin(None)
            .binary(4, b"schema")
            .i32(5, i32::try_from(self.columns).unwrap())
            .end();
        for (column, name) in names.iter().enumerate() {
            if column + 1 == self.columns {
                for _ in 0..self.levels {
                    c.begin(None).binary(4, b"group").i32(5, 1).end();
                }
            }
            c.begin(None).i32(1, self.physical);
            if let Some(n) = self.type_length {
                c.i32(2, n);
            }
            let optional = column >= self.columns - self.null_columns;
            c.i32(3, optional.into()).binary(4, name);
            if let Some(t) = self.converted {
                c.i32(6, t);
            }
            c.end();
        }
        let groups = u64::try_from(self.groups).unwrap();
        if let Some(rows) = (self.footer_rows)(self.rows * i64::try_from(groups).unwrap()) {
            c.i64(3, rows);
        }
        if self.group_list {
            c.list(4, 12, self.declared_groups.unwrap_or(groups));
        }
        for _ in 0..self.groups {
            c.begin(None)
                .list(1, 12, u64::try_from(self.columns).unwrap());
            for (&(start, data_offset, dictionary_offset, total), name) in chunks.iter().zip(&names)
            {
                c.begin(None).i64(2, start).begin(Some(3));
                c.i32(1, self.physical).list(2, 5, 1).element_i32(0);
                c.list(3, 8, 1).element_binary(name);
                c.i32(4, self.codec)
                    .i64(5, self.rows)
                    .i64(6, total)
                    .i64(7, total)
                    .i64(9, data_offset);
                if let Some(d) = dictionary_offset {
                    c.i64(11, d);
                }
                c.end().end();
            }
            c.i64(2, all).i64(3, self.rows).end();
        }
        c.end();
        let footer = c.bytes;
        out.extend_from_slice(&footer);
        let len = self
            .footer_len
            .unwrap_or(u32::try_from(footer.len()).unwrap());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(b"PAR1");
        out
    }
}

/// A `DELTA_BINARY_PACKED` run of `count` values, the first `first`, each next one
/// `step` more, and the last `last` more again: blocks of 128 values in 4 miniblocks,
/// of 0 bits but the one of the last delta, of 32.
pub fn delta_run(first: i64, step: i32, count: u32, last: u32) -> Vec<u8> {
    let mut c = Compact::default();
    let zigzag = |v: i64| ((v << 1) ^ (v >> 63)).cast_unsigned();
    c.varint(128);
    c.varint(4);
    c.varint(u64::from(count));
    c.varint(zigzag(first));
    let deltas = count.saturating_sub(1) as usize;
    for block in 0..deltas.div_ceil(128) {
        c.varint(zigzag(i64::from(step)));
        // The miniblock that holds the last delta, if it is in this block.
        let at = (deltas - 1).checked_sub(block * 128).filter(|&i| i < 128);
        let mut widths = [0_u8; 4];
        if let Some(i) = at {
            widths[i / 32] = 32;
        }
        c.bytes.extend(widths);
        if let Some(i) = at {
            let mut miniblock = [0_u8; 128];
            miniblock[(i % 32) * 4..][..4].copy_from_slice(&last.to_le_bytes());
            c.bytes.extend(miniblock);
        }
    }
    c.bytes
}

/// A `DELTA_BYTE_ARRAY` page of `count` values, each the same `length` bytes: the first has them,
/// and each next one begins with all of the one before.
pub fn repeated(length: u32, count: u32) -> Vec<u8> {
    let mut c = Compact::default();
    // The lengths of the beginnings, 0 and then `length`; and of the rest, the other way.
    for (first, then) in [(0, length), (length, 0)] {
        let zigzag = |v: i64| ((v << 1) ^ (v >> 63)).cast_unsigned();
        let step = i64::from(then) - i64::from(first);
        c.varint(128);
        c.varint(4);
        c.varint(count.into());
        c.varint(zigzag(first.into()));
        for block in 0..(count - 1).div_ceil(128) {
            let least = if block == 0 { step.min(0) } else { 0 };
            c.varint(zigzag(least));
            if block > 0 {
                c.bytes.extend([0; 4]);
                continue;
            }
            c.bytes.extend([32; 4]);
            for value in 0..128 {
                let delta = if value == 0 { step } else { 0 };
                let above = u32::try_from(delta - least).unwrap();
                c.bytes.extend(above.to_le_bytes());
            }
        }
    }
    c.bytes.extend(vec![b'a'; length as usize]);
    c.bytes
}

/// A `DELTA_LENGTH_BYTE_ARRAY` page with no bytes after its lengths, and its number of
/// values. As 64-bit integers its lengths are not negative and add up to exactly 2^64,
/// so that a sum that wraps finds them right; as the format has them, 32-bit integers whose
/// sums wrap, most are negative.
pub fn wrapping_lengths() -> (Vec<u8>, u32) {
    let step = u128::from(i32::MAX.cast_unsigned());
    let sum = |n: u128| step * n * (n - 1) / 2;
    let mut n = 2;
    while sum(n + 1) <= 1 << 64 {
        n += 1;
    }
    // Lengths k·step + first, and `last` more for the last: 2^64 in all.
    let rest = (1 << 64) - sum(n);
    let first = rest / n;
    let last = rest - first * n;
    let count = u32::try_from(n).unwrap();
    let run = delta_run(
        i64::try_from(first).unwrap(),
        i32::MAX,
        count,
        u32::try_from(last).unwrap(),
    );
    (run, count)
}
