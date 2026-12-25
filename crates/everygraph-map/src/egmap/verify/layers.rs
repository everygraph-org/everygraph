// SPDX-License-Identifier: Apache-2.0 OR MIT

//! The rules of the layers (§ 5.6).

use everygraph_core::{ByteSource, NodeArray, index, widen};

use super::super::metadata::{Layer, LayerType};
use super::super::read::{ArrayReader, MapReader};
use super::super::{EgmapError, malformed};
use super::{Bits, Region, is_zero};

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
                if self.info().summary == 0 {
                    self.check_values(name, values, bits)?;
                }
                self.check_statistics(name, values, regions, bits)?;
            }
        }
        Ok(())
    }

    /// The value of each node; sets in `bits` the map positions that have one.
    fn check_values(
        &self,
        name: &str,
        values: &LayerType,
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
        let kinds = match values {
            LayerType::Category(kinds) => Some(widen(kinds.len())),
            _ => None,
        };
        let mut a = self.array(&format!("layers.{name}.node"))?;
        for p in 0..nodes {
            let good = if bits.get(p) {
                match kinds {
                    Some(kinds) => a.get(p)? < kinds,
                    None => true,
                }
            } else {
                is_zero(a.bytes(p)?)
            };
            if !good {
                return Err(malformed(format!(
                    "layer {name}: map position {p} has a kind that is not in the legend, or a value where it has none"
                )));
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
        let array = |a: &str| self.optional(&format!("layers.{name}.{a}"));
        let mut count = self.array(&format!("layers.{name}.region.count"))?;
        let mut others: Vec<_> = ["sum", "min", "max", "m2"]
            .iter()
            .filter_map(|a| array(&format!("region.{a}")))
            .collect();
        let mut hist = array("hist");
        let bars = hist.as_ref().map_or(0, |h| h.count() / self.info().regions);
        for (i, r) in (0_u64..).zip(regions.iter()) {
            let n = count.get(i)?;
            let right = if full {
                n == bits.ones(r.first..r.first + r.nodes)
            } else {
                n <= r.nodes
            };
            let mut none = true;
            for a in &mut others {
                none &= n > 0 || is_zero(a.bytes(i)?);
            }
            let mut binned = Some(0_u64);
            if let Some(h) = &mut hist {
                for b in i * bars..(i + 1) * bars {
                    binned = binned.and_then(|t| h.get(b).ok().and_then(|v| t.checked_add(v)));
                }
            }
            if !right || !none || (hist.is_some() && binned != Some(n)) {
                return Err(malformed(format!(
                    "layer {name}: the count, a statistic or the bins of region {i} disagree"
                )));
            }
        }
        let Some(mut bins) = array("bins") else {
            return Ok(());
        };
        let element = values.element();
        let value = |a: &mut ArrayReader<'_, S>, i| {
            let mut v = Vec::new();
            v.extend_from_slice(a.bytes(i)?);
            Ok::<_, EgmapError>(v)
        };
        let least = value(&mut self.array(&format!("layers.{name}.region.min"))?, 0)?;
        let mut low = value(&mut bins, 0)?;
        let mut good = count.get(0)? == 0 || !element.above(&low, &least);
        for b in 1..bins.count() {
            let next = value(&mut bins, b)?;
            good &= element.above(&next, &low);
            low = next;
        }
        if good {
            Ok(())
        } else {
            Err(malformed(format!(
                "layer {name}: its bins do not increase from its smallest value or below"
            )))
        }
    }
}
