// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The layers of a map (§ 5.6), each from a column with a row for each node: its values in map
//! order, and the statistics and the bars of every region.
//!
//! A pass over the positions adds up the values of each leaf, which tasks do in parts of any size,
//! and each region gets the exact sums of those in it when the walk leaves it. The bars take a byte
//! a node, the bin or the kind of its value: the regions of one depth, whose ids follow one
//! another, are counted from it one after another, so that no bar waits.

use std::cmp::{Ordering, Reverse};
use std::num::NonZeroUsize;
use std::ops::Range;

use everygraph_core::{ByteSink, ByteSource, Memory, NodeArray, index, par, widen};
use everygraph_format::columns::{ColumnType, SectionNames};
use everygraph_format::container::{Domain, ResultKey};

use super::column::{Column, Form, NO_DIGEST};
use super::frame::Regions;
use super::links::{BATCH, VALUES, chunk};
use super::regions::{Walk, column};
use super::{BuildError, Request, digits, go_on, invalid, write};
use crate::array::{array, whole};
use crate::egmap::tally::{Adding, Statistics, Tally, Value, value_of};
use crate::egmap::{EgmapError, Element, KnownLayer, LayerType, MapWriter, Origin, Values};
use crate::egmap::{MAX_BINS, MAX_TEXT};

/// The most bins of a layer of numbers: each has about the same number of nodes, so that a
/// quantile of any regions is known to a part in as many of theirs.
const BINS: usize = 64;
/// The most nodes that the bins are chosen by.
const SAMPLE: usize = 1 << 14;
/// Positions and regions of a task.
const NODES: NonZeroUsize = NonZeroUsize::new(1 << 12).expect("not zero");
const REGIONS: NonZeroUsize = NonZeroUsize::new(64).expect("not zero");
/// The least rows of a task that looks for the kinds of a column, and the most tasks.
const ROWS: usize = 1 << 16;
const TASKS: usize = 256;

/// Why a layer is not in the map.
const NO_LAYER: &str = "a map has colours for numbers, texts and booleans only";
const INFINITE: &str = "it has an infinite value";
const KINDS: &str = "it has more than 256 kinds";
const LONG: &str = "one of its kinds has more than 1,024 bytes";
pub(super) const NO_ROOM: &str = "a map has room for 1 MiB about its layers, and for 1,820 of them";

/// What a map can be coloured by: one value for each node.
#[derive(Clone, Copy, Debug)]
pub struct Layer<'a> {
    /// The name that a reader shows.
    pub title: &'a str,
    /// The unit of the values.
    pub unit: Option<&'a str>,
    /// Where they are.
    pub from: LayerFrom<'a>,
}

/// Where the values of a layer are in the graph file.
#[derive(Clone, Copy, Debug)]
pub enum LayerFrom<'a> {
    /// The column of the nodes of this name.
    Column(&'a str),
    /// A column of a result with a row for each node.
    Result {
        /// The key of the result.
        key: &'a ResultKey,
        /// The name of its column.
        column: &'a str,
    },
}

/// The `<name>` of the layer of place `place` in the map.
pub(super) fn name(place: usize) -> String {
    format!("l{}", place + 1)
}

/// What a pass over the column of a layer finds: a plan has it, so that a build does not look for
/// it again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Known {
    /// Its place among those that the request asks for.
    pub(super) place: usize,
    /// Of floats, the least and the largest exponent.
    exponents: (u32, u32),
    /// Whether a node has no value.
    missing: bool,
    /// Of a category, a code of each kind in the column and its place in the legend, in the order
    /// of the codes. A dictionary may have the text of a kind under other codes too.
    kinds: Vec<(u32, u8)>,
}

/// The type of the values of a layer from a column of the type `ty`, that of a category without
/// its kinds; `None` where a map has none.
fn type_of(ty: ColumnType) -> Option<LayerType> {
    Some(match ty {
        ColumnType::UInt8 => LayerType::Uint8,
        ColumnType::UInt16 => LayerType::Uint16,
        ColumnType::UInt32 => LayerType::Uint32,
        ColumnType::UInt64 => LayerType::Uint64,
        ColumnType::Int8 | ColumnType::Int16 | ColumnType::Int32 => LayerType::Int32,
        ColumnType::Int64 => LayerType::Int64,
        ColumnType::Float32 => LayerType::Float32,
        ColumnType::Float64 => LayerType::Float64,
        ColumnType::Decimal128 { scale, .. } => LayerType::Decimal128(scale),
        ColumnType::Decimal256 { scale, .. } => LayerType::Decimal256(scale),
        ColumnType::Bool | ColumnType::Dictionary(_) => LayerType::Category(Vec::new()),
        _ => return None,
    })
}

/// The column of `layer`, and its name in the graph file.
fn open<'f, S: ByteSource>(
    request: &Request<'f, S>,
    layer: &Layer<'_>,
) -> Result<(Column<'f>, SectionNames), BuildError> {
    let file = request.file;
    let names = match layer.from {
        LayerFrom::Column(name) => SectionNames::new("nodes", name),
        LayerFrom::Result { key, column } => {
            let title = layer.title;
            let found = file.find_columns(key)?;
            let found =
                found.ok_or_else(|| invalid(format!("the result of {title} is not stored")))?;
            if found.descriptor().domain != Domain::Nodes {
                return Err(invalid(format!(
                    "the result of {title} has not a row for each node"
                )));
            }
            found.column(column)?;
            SectionNames::new(found.name(), column)
        }
    };
    let rows = ("the nodes of the graph", request.lists.nodes().into());
    Ok((Column::open(file, &names, rows)?, names))
}

impl Known {
    /// That of the layer at `place`, or why the map has not it.
    pub(super) fn of<S: ByteSource>(
        request: &Request<'_, S>,
        place: usize,
    ) -> Result<Result<Self, &'static str>, BuildError> {
        let layer = &request.layers[place];
        let (values, _) = open(request, layer)?;
        let Some(ty) = type_of(values.ty()) else {
            return Ok(Err(NO_LAYER));
        };
        let mut known = Self {
            place,
            exponents: (0, 0),
            missing: values.has_nulls(),
            kinds: Vec::new(),
        };
        if matches!(ty, LayerType::Category(_)) {
            let Some(kinds) = Kinds::of(&values, index(request.lists.nodes().into()))? else {
                return Ok(Err(KINDS));
            };
            if kinds.0.iter().any(|kind| kind.text.len() > MAX_TEXT) {
                return Ok(Err(LONG));
            }
            known.kinds = kinds.legend();
        } else if values.form() == Some(Form::Float) {
            let floats = values.floats();
            if floats.infinite {
                return Ok(Err(INFINITE));
            }
            known.exponents = floats.exponents;
            known.missing |= floats.nan;
        }
        Ok(Ok(known))
    }

    /// What the metadata says of it.
    pub(super) fn describe<S: ByteSource>(
        &self,
        request: &Request<'_, S>,
    ) -> Result<KnownLayer, BuildError> {
        let layer = &request.layers[self.place];
        let (values, names) = open(request, layer)?;
        let mut ty = type_of(values.ty()).ok_or_else(|| invalid(NO_LAYER))?;
        if let LayerType::Category(legend) = &mut ty {
            let text = |place| {
                let of = self.kinds.iter().find(|kind| usize::from(kind.1) == place);
                let text = of.map_or(Ok(""), |kind| values.text(kind.0));
                text.map(str::to_owned)
            };
            *legend = (0..self.kinds.len()).map(text).collect::<Result<_, _>>()?;
        }
        Ok(KnownLayer {
            title: layer.title.to_owned(),
            origin: match layer.from {
                LayerFrom::Column(name) => {
                    let digest = request.file.column_digest(&names.column)?;
                    let digest = digest.ok_or_else(|| values.wrong(NO_DIGEST))?;
                    Origin::Column {
                        name: name.to_owned(),
                        digest: Some(*digest.as_bytes()),
                    }
                }
                LayerFrom::Result { key, column } => Origin::Result {
                    operation: key.operation().to_owned(),
                    column: Some(column.to_owned()),
                    key: request.stored.then(|| digits(key)).transpose()?,
                },
            },
            values: ty,
            unit: layer.unit.map(str::to_owned),
            approximate: false,
        })
    }

    /// The bytes that a plan holds for it, and a build to know it by.
    pub(super) fn held(&self) -> u64 {
        widen(size_of::<Self>() + size_of::<&Self>() + size_of_val(&self.kinds[..]))
    }

    /// The place in the legend of the code `code` of `values`, the column of this layer.
    fn place(&self, values: &Column<'_>, code: u32) -> Option<u8> {
        if let Ok(at) = self.kinds.binary_search_by_key(&code, |kind| kind.0) {
            return Some(self.kinds[at].1);
        }
        let text = values.text(code).ok()?;
        let mut kinds = self.kinds.iter();
        kinds
            .find(|kind| values.text(kind.0).is_ok_and(|own| own == text))
            .map(|kind| kind.1)
    }

    /// The bytes that its arrays take while they are made, for `nodes` nodes and `regions`
    /// regions: the statistics, then for each node its bar and whether it has a value, with a
    /// count for each region.
    pub(super) fn bytes<S: ByteSource>(
        &self,
        request: &Request<'_, S>,
        (nodes, regions): (u64, u64),
    ) -> Result<u64, BuildError> {
        let (values, _) = open(request, &request.layers[self.place])?;
        let element = type_of(values.ty()).map(|ty| ty.element());
        let of_numbers = element.filter(|_| values.form().is_some());
        let statistics = of_numbers.map_or(0, |element| widen(stride(element))) * regions;
        let valid = if self.missing { nodes.div_ceil(8) } else { 0 };
        Ok(statistics.max(nodes + valid + 4 * regions))
    }
}

/// A text of a column of text or booleans, under a code that it has there, and its rows.
struct Kind<'f> {
    code: u32,
    text: &'f str,
    rows: u64,
}

/// Some kinds of a column, in the order of their codes: no two have one text.
struct Kinds<'f>(Vec<Kind<'f>>);

impl<'f> Kinds<'f> {
    /// Those of the `rows` rows of `values`; `None` where there are more than a legend has.
    fn of(values: &Column<'f>, rows: usize) -> Result<Option<Self>, BuildError> {
        let grain = NonZeroUsize::new(ROWS.max(rows.div_ceil(TASKS)));
        let parts = par::map_ranges(rows, grain.unwrap_or(NODES), |range| {
            let mut some = Self(Vec::new());
            for code in range.filter_map(|row| values.kind(widen(row))) {
                if !some.add(values, code, 1)? {
                    return Ok(None);
                }
            }
            Ok::<_, BuildError>(Some(some))
        });
        let mut all = Self(Vec::new());
        for part in parts {
            let Some(part) = part? else {
                return Ok(None);
            };
            for kind in part.0 {
                if !all.add(values, kind.code, kind.rows)? {
                    return Ok(None);
                }
            }
        }
        Ok(Some(all))
    }

    /// Adds `rows` rows of the code `code`. False once there are more texts than a legend has.
    fn add(&mut self, values: &Column<'f>, code: u32, rows: u64) -> Result<bool, BuildError> {
        let at = match self.0.binary_search_by_key(&code, |kind| kind.code) {
            Ok(at) => at,
            Err(place) => {
                let text = values.text(code)?;
                self.0
                    .iter()
                    .position(|kind| kind.text == text)
                    .unwrap_or_else(|| {
                        self.0.insert(
                            place,
                            Kind {
                                code,
                                text,
                                rows: 0,
                            },
                        );
                        place
                    })
            }
        };
        self.0[at].rows += rows;
        Ok(self.0.len() <= MAX_BINS)
    }

    /// The code of each and its place in the legend: the text of the most rows first, and of equals
    /// the first in byte order.
    fn legend(self) -> Vec<(u32, u8)> {
        let mut kinds = self.0;
        kinds.sort_unstable_by_key(|kind| (Reverse(kind.rows), kind.text));
        let mut places: Vec<_> = kinds
            .iter()
            .map(|kind| kind.code)
            .zip(0..=u8::MAX)
            .collect();
        places.sort_unstable();
        places
    }
}

/// The bytes of the statistics of a region whose values are of the type `element`.
fn stride(element: Element) -> usize {
    element.sum().width() + 2 * element.width() + Element::F64.width()
}

/// What the layers of a map are made from.
pub(super) struct Layers<'a, S> {
    pub(super) request: &'a Request<'a, S>,
    pub(super) regions: &'a Regions,
    /// The node at each map position.
    pub(super) order: &'a NodeArray<u32>,
    pub(super) memory: &'a Memory,
}

/// The bar of each map position, and a bit for each that has a value, if one has none.
struct Bars {
    of: NodeArray<u8>,
    valid: Option<NodeArray<u8>>,
}

impl Bars {
    fn at(&self, p: usize) -> Option<u8> {
        let has = |bits: &NodeArray<u8>| bits[p / 8] >> (p % 8) & 1 == 1;
        self.valid.as_ref().is_none_or(has).then(|| self.of[p])
    }
}

impl<S: ByteSource + Sync> Layers<'_, S> {
    /// Writes the arrays of `layer`, whose name in the map is `name`. False when a statistic of
    /// it does not fit its type: what is written then is no part of a map.
    pub(super) fn write<K: ByteSink>(
        &self,
        name: &str,
        layer: &Known,
        writer: &mut MapWriter<K>,
    ) -> Result<bool, BuildError> {
        let (values, _) = open(self.request, &self.request.layers[layer.place])?;
        let element = type_of(values.ty()).map(|ty| ty.element());
        let element = element.ok_or_else(|| invalid(NO_LAYER))?;
        let (bars, count) = if values.form().is_some() {
            let numbers = Numbers {
                layers: self,
                values: &values,
                element,
                adding: Adding::new(element, layer.exponents),
            };
            let Some(least) = numbers.write(name, writer)? else {
                return Ok(false);
            };
            let bins = numbers.bins(least);
            let bytes: Vec<u8> = (bins.iter())
                .flat_map(|low| &low[..element.width()])
                .copied()
                .collect();
            let of_bins = Values::Raw(element, &bytes);
            write(writer, &format!("layers.{name}.bins"), of_bins)?;
            let bar = |value: Value| {
                let bin = bins.partition_point(|low| !element.above(low, &value));
                u8::try_from(bin.saturating_sub(1)).unwrap_or(u8::MAX)
            };
            let bar = |p: usize| numbers.value(p).map(bar);
            (self.bars(layer, bar)?, bins.len())
        } else {
            let bar = |p: usize| {
                let code = values.kind(self.order[p].into())?;
                layer.place(&values, code)
            };
            let bars = self.bars(layer, bar)?;
            let nodes = Values::U8(whole(&bars.of));
            write(writer, &format!("layers.{name}.node"), nodes)?;
            (bars, layer.kinds.len())
        };
        if let Some(valid) = &bars.valid {
            write(
                writer,
                &format!("layers.{name}.valid"),
                Values::U8(whole(valid)),
            )?;
        }
        self.histogram(name, &bars, count, writer)?;
        Ok(true)
    }

    /// The bars of the positions, of which `bar` gives one, or `None` without a value.
    fn bars(
        &self,
        layer: &Known,
        bar: impl Fn(usize) -> Option<u8> + Send + Sync,
    ) -> Result<Bars, BuildError> {
        let nodes = self.order.len();
        let of = array(self.memory, "map layer bars", nodes, |p| {
            bar(p).unwrap_or(0)
        })?;
        let valid = |byte: usize| {
            let some = (0..8).filter(|bit| 8 * byte + bit < nodes && bar(8 * byte + bit).is_some());
            some.fold(0, |valid, bit| valid | 1 << bit)
        };
        let bytes = nodes.div_ceil(8);
        let valid = (layer.missing).then(|| array(self.memory, "map layer bars", bytes, valid));
        Ok(Bars {
            of,
            valid: valid.transpose()?,
        })
    }

    /// Writes how many nodes of each region are in each of the `count` bars of `bars`, and in all.
    fn histogram<K: ByteSink>(
        &self,
        name: &str,
        bars: &Bars,
        count: usize,
        writer: &mut MapWriter<K>,
    ) -> Result<(), BuildError> {
        let regions = self.regions;
        let mut all = array(self.memory, "map layer bars", regions.count(), |_| 0_u32)?;
        writer.begin_array(
            &format!("layers.{name}.hist"),
            Element::U64,
            chunk(Element::U64),
        )?;
        // Without a kind no node has a value.
        let some = VALUES.checked_div(count);
        for from in (0..some.map_or(0, |_| regions.count())).step_by(some.unwrap_or(1)) {
            go_on(self.request.stop)?;
            let len = some.unwrap_or(1).min(regions.count() - from);
            let made = par::map_ranges(len, REGIONS, |range| {
                let mut rows = zeros(range.len() * count);
                for (row, g) in rows.chunks_exact_mut(count).zip(range) {
                    let of = regions.positions(from + g).filter_map(|p| bars.at(p));
                    of.for_each(|bar| row[usize::from(bar)] += 1);
                }
                rows
            });
            let mut g = from;
            for rows in made {
                writer.write_values(Values::U64(&rows))?;
                for row in rows.chunks_exact(count) {
                    let of_all = row.iter().sum::<u64>();
                    all[g] = u32::try_from(of_all).unwrap_or(u32::MAX);
                    g += 1;
                }
            }
        }
        writer.end_array()?;
        let array = format!("layers.{name}.region.count");
        column(writer, &array, regions.count(), |g| u64::from(all[g]))
    }
}

fn zeros(len: usize) -> Vec<u64> {
    std::iter::repeat_n(0, len).collect()
}

/// A layer of numbers.
struct Numbers<'a, S> {
    layers: &'a Layers<'a, S>,
    values: &'a Column<'a>,
    element: Element,
    adding: Adding,
}

/// What a task makes of a range of positions: the bytes of their values, and what these add up to
/// in each leaf.
type Part = (Vec<u8>, Vec<(usize, Tally)>);

impl<S: ByteSource + Sync> Numbers<'_, S> {
    /// The value of the node at map position `p`, `None` for a null or a NaN.
    fn value(&self, p: usize) -> Option<Value> {
        let row = self.layers.order[p].into();
        let is_nan = self.element.is_float() && self.values.float(row).is_nan();
        let value = || value_of(&self.values.number(row)[..self.element.width()]);
        (self.values.is_valid(row) && !is_nan).then(value)
    }

    fn part(&self, range: Range<usize>) -> Part {
        let (mut bytes, mut leaves): Part = (Vec::new(), Vec::new());
        for (p, leaf) in self.layers.regions.homes(range) {
            if leaves.last().is_none_or(|last| last.0 != leaf) {
                leaves.push((leaf, self.adding.none()));
            }
            let value = self.value(p);
            let own = &value.unwrap_or_default()[..self.element.width()];
            bytes.extend_from_slice(own);
            if let Some((_, tally)) = leaves.last_mut().filter(|_| value.is_some()) {
                self.adding.add(tally, own);
            }
        }
        (bytes, leaves)
    }

    /// The end of the positions from `from` on that are made at once: their values and what these
    /// add up to, in vectors that double, take two thirds of what may wait.
    fn end(&self, from: usize) -> usize {
        let regions = self.layers.regions;
        let nodes = BATCH / (2 * self.element.width());
        let leaves = BATCH / (2 * self.adding.bytes());
        let next = regions.leaf_at(from) + leaves;
        let next = regions.leaves.get(next).map(|&g| regions.first[g as usize]);
        let all = self.layers.order.len();
        next.map_or(all, |first| first as usize)
            .min(all)
            .min(from + nodes)
    }

    /// Writes the values and the statistics of the regions, and gives the least value; `None` when
    /// a statistic does not fit its type.
    fn write<K: ByteSink>(
        &self,
        name: &str,
        writer: &mut MapWriter<K>,
    ) -> Result<Option<Value>, BuildError> {
        let (regions, adding, element) = (self.layers.regions, &self.adding, self.element);
        let (count, own) = (regions.count(), stride(element));
        let mut stored = array(self.layers.memory, "map layer regions", count * own, |_| {
            0_u8
        })?;
        // Where each statistic is in the bytes of a region.
        let (sum, width) = (element.sum().width(), element.width());
        let places = [
            ("sum", element.sum(), 0),
            ("min", element, sum),
            ("max", element, sum + width),
            ("m2", Element::F64, sum + 2 * width),
        ];
        let (mut fits, mut least) = (true, Value::default());
        let mut shut = |g: usize, tally: Tally, around: Option<&mut Tally>| {
            let found = adding.statistics(&tally);
            fits &= found.is_some();
            let of: Statistics = found.unwrap_or_default();
            let of = [of.sum, of.least, of.most, of.m2];
            for ((_, element, at), value) in places.iter().zip(&of) {
                let at = g * own + at;
                for (i, &byte) in value[..element.width()].iter().enumerate() {
                    stored[at + i] = byte;
                }
            }
            match around {
                Some(around) => adding.join(around, &tally),
                None => least = of[1],
            }
        };
        let mut walk = Walk::new(regions);
        let array = format!("layers.{name}.node");
        writer.begin_array(&array, element, chunk(element))?;
        let mut from = 0;
        while from < self.layers.order.len() {
            go_on(self.layers.request.stop)?;
            let end = self.end(from);
            let made = par::map_ranges(end - from, NODES, |r| {
                self.part(from + r.start..from + r.end)
            });
            for (bytes, leaves) in made {
                let written = writer.write_values(Values::Raw(element, &bytes));
                written.map_err(|e| match e {
                    // A −0.0, or a decimal of too many digits.
                    EgmapError::Invalid(what) => self.values.wrong(&format!("is damaged: {what}")),
                    e => e.into(),
                })?;
                for (leaf, part) in leaves {
                    let tally = walk.enter(leaf, || adding.none(), &mut shut);
                    adding.join(tally, &part);
                }
            }
            from = end;
        }
        writer.end_array()?;
        walk.end(&mut shut);
        if !fits {
            return Ok(None);
        }
        for (what, element, at) in places {
            let array = format!("layers.{name}.region.{what}");
            writer.begin_array(&array, element, chunk(element))?;
            let some = BATCH / (3 * element.width());
            for from in (0..count).step_by(some) {
                let some = from..count.min(from + some);
                let bytes = some.flat_map(|g| (0..element.width()).map(move |i| g * own + at + i));
                let bytes: Vec<u8> = bytes.map(|at| stored[at]).collect();
                writer.write_values(Values::Raw(element, &bytes))?;
            }
            writer.end_array()?;
        }
        Ok(Some(least))
    }

    /// The least value of each bin, by nodes that are far apart on the map; `least` is the least of
    /// all, 0 where there is no value.
    fn bins(&self, least: Value) -> Vec<Value> {
        let nodes = self.layers.order.len();
        let some = (0..nodes).step_by(nodes.div_ceil(SAMPLE).max(1));
        let mut some: Vec<Value> = some.filter_map(|p| self.value(p)).collect();
        let above = |a: &Value, b: &Value| self.element.above(a, b);
        some.sort_unstable_by(|a, b| match (above(a, b), above(b, a)) {
            (true, _) => Ordering::Greater,
            (_, true) => Ordering::Less,
            _ => Ordering::Equal,
        });
        let mut bins = Vec::from([least]);
        for i in 1..BINS {
            let low = some.get(i * some.len() / BINS);
            bins.extend(low.filter(|low| bins.last().is_some_and(|last| above(low, last))));
        }
        bins
    }
}
