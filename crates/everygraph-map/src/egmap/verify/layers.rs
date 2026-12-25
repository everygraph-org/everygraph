// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The rules of the layers (§ 5.6).

use everygraph_core::{ByteSource, ExactSum, NodeArray, index};

use super::super::metadata::{Layer, LayerType, MAX_BINS};
use super::super::read::{ArrayReader, MapReader};
use super::super::wide::Wide;
use super::super::{EgmapError, Element, malformed};
use super::{Bits, Region, is_zero};

/// A value of a layer: its bytes, and zeros after them.
type Value = [u8; 32];

fn value_of(bytes: &[u8]) -> Value {
    let mut value = [0; 32];
    value[..bytes.len()].copy_from_slice(bytes);
    value
}

/// The statistics of a layer over the nodes of the map, from `.node`.
struct Whole {
    /// `None` before the first value.
    ends: Option<(Value, Value)>,
    sum: Wide,
    rounded: ExactSum,
    bars: [u64; MAX_BINS],
}

/// Some statistics of a region and of its children, read side by side.
struct Sides<'r, S> {
    count: ArrayReader<'r, S>,
    /// The sum, the least and the largest value: not of a category.
    numbers: Option<[ArrayReader<'r, S>; 3]>,
    hist: Option<ArrayReader<'r, S>>,
}

impl<S: ByteSource> MapReader<S> {
    /// Checks every layer that this version knows; `bits` is room for one bit a node.
    pub(super) fn check_layers(
        &self,
        regions: &NodeArray<Region>,
        bits: &mut Bits,
    ) -> Result<(), EgmapError> {
        for (name, layer) in &self.metadata().layers {
            if let Layer::Known(known) = layer {
                let values = &known.values;
                let bins = self.check_bins(name, values)?;
                if self.info().summary == 0 {
                    self.check_values(name, values, &bins, bits)?;
                }
                self.check_statistics(name, values, regions, bits)?;
                self.check_children(name, values, regions)?;
            }
        }
        Ok(())
    }

    fn of_layer(&self, name: &str, array: &str) -> Option<ArrayReader<'_, S>> {
        self.optional(&format!("layers.{name}.{array}"))
    }

    /// The lowest value of each bin, none for a layer without them.
    fn check_bins(&self, name: &str, values: &LayerType) -> Result<Vec<Value>, EgmapError> {
        let mut lows = Vec::new();
        let Some(mut bins) = self.of_layer(name, "bins") else {
            return Ok(lows);
        };
        let element = values.element();
        for b in 0..bins.count() {
            let low = value_of(bins.bytes(b)?);
            if lows.last().is_some_and(|last| !element.above(&low, last)) {
                return Err(malformed(format!("layer {name}: its bins do not increase")));
            }
            lows.push(low);
        }
        let mut count = self.array(&format!("layers.{name}.region.count"))?;
        let mut least = self.array(&format!("layers.{name}.region.min"))?;
        let above =
            |low: &Value| Ok::<_, EgmapError>(element.above(low, &value_of(least.bytes(0)?)));
        if count.get(0)? > 0 && lows.first().map(above).transpose()? == Some(true) {
            return Err(malformed(format!(
                "layer {name}: a value below its first bin"
            )));
        }
        Ok(lows)
    }

    /// The value of each node, and the root's statistics of them; sets in `bits` the map
    /// positions that have one.
    fn check_values(
        &self,
        name: &str,
        values: &LayerType,
        bins: &[Value],
        bits: &mut Bits,
    ) -> Result<(), EgmapError> {
        let nodes = self.info().nodes;
        let valid = format!("layers.{name}.valid");
        match self.optional(&valid) {
            None => bits.0.fill(u64::MAX),
            Some(mut a) => {
                bits.0.fill(0);
                for i in 0..a.count() {
                    bits.0[index(i / 8)] |= a.get(i)? << (8 * (i % 8));
                }
                let (known, set) = (
                    bits.ones(0..nodes),
                    bits.ones(0..nodes.next_multiple_of(64)),
                );
                if known == nodes || set != known {
                    return Err(malformed(format!(
                        "section {valid} marks every node, or one past the last"
                    )));
                }
            }
        }
        let element = values.element();
        let mut whole = Whole {
            ends: None,
            sum: Wide::default(),
            rounded: ExactSum::new(),
            bars: [0; MAX_BINS],
        };
        let mut a = self.array(&format!("layers.{name}.node"))?;
        for p in 0..nodes {
            let bytes = a.bytes(p)?;
            if !bits.get(p) {
                if !is_zero(bytes) {
                    return Err(malformed(format!(
                        "layer {name}: map position {p} has a value where it has none"
                    )));
                }
                continue;
            }
            let bar = if let LayerType::Category(kinds) = values {
                let kind = usize::from(bytes[0]);
                if kind >= kinds.len() {
                    return Err(malformed(format!(
                        "layer {name}: map position {p} has a kind that is not in the legend"
                    )));
                }
                Some(kind)
            } else {
                let value = value_of(bytes);
                match element.float(bytes) {
                    Some(v) => whole.rounded.add(v),
                    None => whole.sum = whole.sum.plus(element.integer(bytes)),
                }
                let (least, most) = whole.ends.get_or_insert((value, value));
                if element.above(least, &value) {
                    *least = value;
                }
                if element.above(&value, most) {
                    *most = value;
                }
                bins.partition_point(|low| !element.above(low, &value))
                    .checked_sub(1)
            };
            if let Some(bar) = bar {
                whole.bars[bar] += 1;
            }
        }
        self.check_root(name, values, &whole)
    }

    /// The statistics of the root against those of all the values.
    fn check_root(&self, name: &str, values: &LayerType, whole: &Whole) -> Result<(), EgmapError> {
        let bad = |what: &str| {
            Err(malformed(format!(
                "layer {name}: the root's {what} is not that of the nodes"
            )))
        };
        let root = |array: &str| {
            let a = self.of_layer(name, array);
            a.map(|mut a| a.bytes(0).map(value_of)).transpose()
        };
        let (least, most) = whole.ends.unwrap_or_default();
        if root("region.min")?.is_some_and(|v| v != least) {
            return bad("min");
        }
        if root("region.max")?.is_some_and(|v| v != most) {
            return bad("max");
        }
        let sum = values.sum();
        let same = |v: Value| match sum.float(&v) {
            Some(v) => v.to_bits() == whole.rounded.value().to_bits(),
            None => sum.integer(&v) == whole.sum,
        };
        if root("region.sum")?.is_some_and(|v| !same(v)) {
            return bad("sum");
        }
        if let Some(mut hist) = self.of_layer(name, "hist") {
            for (b, &bar) in (0..hist.count() / self.info().regions).zip(&whole.bars) {
                if hist.get(b)? != bar {
                    return bad("hist");
                }
            }
        }
        Ok(())
    }

    /// The statistics and the bins of each region.
    fn check_statistics(
        &self,
        name: &str,
        values: &LayerType,
        regions: &NodeArray<Region>,
        bits: &Bits,
    ) -> Result<(), EgmapError> {
        let full = self.info().summary == 0;
        let mut count = self.array(&format!("layers.{name}.region.count"))?;
        let mut others: Vec<_> = ["sum", "m2", "min", "max"]
            .iter()
            .filter_map(|a| self.of_layer(name, &format!("region.{a}")))
            .collect();
        let mut hist = self.of_layer(name, "hist");
        let bars = hist.as_ref().map_or(0, |h| h.count() / self.info().regions);
        for (i, r) in (0_u64..).zip(regions.iter()) {
            let n = count.get(i)?;
            let mut good = if full {
                n == bits.ones(r.first..r.first + r.nodes)
            } else {
                n <= r.nodes
            };
            if n == 0 {
                for a in &mut others {
                    good &= is_zero(a.bytes(i)?);
                }
            } else if let [_, _, least, most] = &mut others[..] {
                good &= !values.element().above(least.bytes(i)?, most.bytes(i)?);
            }
            if let Some(h) = &mut hist {
                let mut binned = Some(0_u64);
                for b in i * bars..(i + 1) * bars {
                    let bar = h.get(b)?;
                    binned = binned.and_then(|t| t.checked_add(bar));
                }
                good &= binned == Some(n);
            }
            if !good {
                return Err(malformed(format!(
                    "layer {name}: the count, a statistic or the bins of region {i} disagree"
                )));
            }
        }
        Ok(())
    }

    fn sides(&self, name: &str) -> Result<Sides<'_, S>, EgmapError> {
        let of = |array: &str| self.of_layer(name, array);
        let numbers = of("region.sum").zip(of("region.min")).zip(of("region.max"));
        Ok(Sides {
            count: self.array(&format!("layers.{name}.region.count"))?,
            numbers: numbers.map(|((sum, least), most)| [sum, least, most]),
            hist: of("hist"),
        })
    }

    /// Each region against its children, whose statistics are part of its own, or all of
    /// them when the children hold all its nodes. The children of a parent have
    /// consecutive ids, so every array is read forwards.
    fn check_children(
        &self,
        name: &str,
        values: &LayerType,
        regions: &NodeArray<Region>,
    ) -> Result<(), EgmapError> {
        let (element, sum) = (values.element(), values.sum());
        let (mut above, mut below) = (self.sides(name)?, self.sides(name)?);
        let hist = above.hist.as_ref();
        let bars = hist.map_or(0, |h| h.count() / self.info().regions);
        let mut child = 1;
        for (p, r) in (0_u64..).zip(regions.iter()) {
            let children = child..child + u64::from(r.children);
            child = children.end;
            if r.children == 0 {
                continue;
            }
            let whole = r.held == r.nodes;
            // Counts of at most the nodes of each: no sum of them wraps.
            let holds = |all: u64, part: u64| part == all || (part < all && !whole);
            let mut count = 0;
            let mut total = Wide::default();
            let mut ends: Option<(Value, Value)> = None;
            let mut held = [0_u64; MAX_BINS];
            for c in children {
                let n = below.count.get(c)?;
                count += n;
                if let Some([amount, least, most]) = &mut below.numbers {
                    total = total.plus(sum.integer(amount.bytes(c)?));
                    let own = (value_of(least.bytes(c)?), value_of(most.bytes(c)?));
                    if n > 0 {
                        let (least, most) = ends.get_or_insert(own);
                        if element.above(least, &own.0) {
                            *least = own.0;
                        }
                        if element.above(&own.1, most) {
                            *most = own.1;
                        }
                    }
                }
                if let Some(h) = &mut below.hist {
                    for (bar, b) in held.iter_mut().zip(c * bars..(c + 1) * bars) {
                        *bar += h.get(b)?;
                    }
                }
            }
            let mut good = holds(above.count.get(p)?, count);
            if let Some([amount, least, most]) = &mut above.numbers {
                let own = (value_of(least.bytes(p)?), value_of(most.bytes(p)?));
                if let Some((least, most)) = ends {
                    good &= if whole {
                        own == (least, most)
                    } else {
                        !element.above(&own.0, &least) && !element.above(&most, &own.1)
                    };
                }
                // The sum of a float is rounded in each region.
                if whole && sum != Element::F64 {
                    good &= sum.integer(amount.bytes(p)?) == total;
                }
            }
            if let Some(h) = &mut above.hist {
                for (&bar, b) in held.iter().zip(p * bars..(p + 1) * bars) {
                    good &= holds(h.get(b)?, bar);
                }
            }
            if !good {
                return Err(malformed(format!(
                    "layer {name}: the children of region {p} have other values than it"
                )));
            }
        }
        Ok(())
    }
}
