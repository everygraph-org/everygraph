// SPDX-License-Identifier: Apache-2.0 OR MIT

//! What a map is made of: the keys of what its phases store, and its texts.

use std::path::Path;

use everygraph_community::hierarchy::{self, Hierarchy, HierarchyError, PairWeight};
use everygraph_community::map::measure::{self, Counted};
use everygraph_community::map::{self, MapOptions, StoredMap};
use everygraph_engine::run::Call;
use everygraph_format::container::{Container, ResultKey};
use everygraph_io::{FileSource, MmapSource};
use everygraph_kernels::operation::{Entry, Value};
use everygraph_map::egmap::{MapReader, Metadata, Source, Weight};
use everygraph_map::layout::{self, StoredLayout};

use super::{Asked, Phase, engine};

/// What a pair counts in the groups of a map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum By {
    Pairs,
    Edges,
    Column(String),
}

impl By {
    /// That of a graph with the column `weight` declared as its weight, if one was, some of whose
    /// pairs may repeat; or 1 with `no_weight`.
    fn of(weight: Option<&str>, repeats: bool, no_weight: bool) -> Self {
        match weight {
            _ if no_weight => Self::Pairs,
            Some(name) => Self::Column(name.to_owned()),
            None if repeats => Self::Edges,
            None => Self::Pairs,
        }
    }

    pub(super) fn weight(&self) -> Option<PairWeight<'_>> {
        match self {
            Self::Pairs => None,
            Self::Edges => Some(PairWeight::Edges),
            Self::Column(name) => Some(PairWeight::Column(name)),
        }
    }

    /// As the map says it.
    pub(super) fn shown(&self) -> Weight {
        match self {
            Self::Pairs => Weight::Pairs,
            Self::Edges => Weight::Events,
            Self::Column(name) => Weight::Sum(name.clone()),
        }
    }

    pub(super) fn counted(&self) -> Counted {
        match self {
            Self::Pairs => Counted::Pairs,
            Self::Edges => Counted::Events,
            Self::Column(name) => Counted::Sum(name.clone()),
        }
    }

    /// The call of `entry` that weighs each pair so.
    pub(super) fn call(&self, entry: &'static Entry) -> Call {
        let weight = match self {
            Self::Pairs => Value::Choice("pairs"),
            Self::Edges => Value::Choice("edges"),
            Self::Column(name) => Value::Text(name.clone()),
        };
        (entry.call([("weight", weight)])).expect("communities take each of these weights")
    }
}

/// The keys of what the phases store, and what is counted.
pub(super) struct Keys {
    pub(super) by: By,
    pub(super) options: MapOptions,
    pub(super) communities: ResultKey,
    pub(super) tree: ResultKey,
    counted: Vec<Counted>,
    pub(super) layout: ResultKey,
}

impl Keys {
    /// Those of the graph of `file`, with the column `weight` declared as its weight, if one was,
    /// some of whose pairs may repeat.
    pub(super) fn of(
        file: &Container<MmapSource>,
        (weight, repeats): (Option<&str>, bool),
        no_weight: bool,
    ) -> Result<Self, HierarchyError> {
        let by = By::of(weight, repeats, no_weight);
        let leiden = hierarchy::options(by.call(&hierarchy::KEPT).args());
        let options = MapOptions {
            leiden,
            ..MapOptions::default()
        };
        let graph = file.graph_identity()?;
        let (communities, tree) = match by.weight() {
            None => (
                hierarchy::key(graph, &options.leiden)?,
                map::key(graph, &options)?,
            ),
            Some(weight) => (
                hierarchy::weighted_key(graph, &options.leiden, weight)?,
                map::weighted_key(graph, &options, weight)?,
            ),
        };
        let mut counted = vec![by.counted()];
        for of in [Counted::Pairs, Counted::Events] {
            let is = of == Counted::Pairs || repeats;
            if is && !counted.contains(&of) {
                counted.push(of);
            }
        }
        Ok(Self {
            layout: layout::key(graph, &tree)?,
            by,
            options,
            communities,
            tree,
            counted,
        })
    }

    /// The phases that `file` keeps, in their order and without a gap.
    pub(super) fn kept(&self, file: &Container<MmapSource>) -> Result<Vec<Phase>, HierarchyError> {
        let mut kept = Vec::new();
        if Hierarchy::find(file, &self.communities)?.is_some() {
            kept.push(Phase::Communities);
            if StoredMap::find(file, &self.tree)?.is_some() && self.uncounted(file)?.is_empty() {
                kept.push(Phase::Hierarchy);
                if StoredLayout::find(file, &self.layout)?.is_some() {
                    kept.push(Phase::Layout);
                }
            }
        }
        Ok(kept)
    }

    /// What is not counted yet in the groups of the tree that `file` keeps.
    pub(super) fn uncounted(
        &self,
        file: &Container<MmapSource>,
    ) -> Result<Vec<(&Counted, ResultKey)>, HierarchyError> {
        let graph = file.graph_identity()?;
        let mut missing = Vec::new();
        for of in &self.counted {
            let key = measure::key(graph, &self.tree, of)?;
            if file.find_result(&key)?.is_none() {
                missing.push((of, key));
            }
        }
        Ok(missing)
    }
}

/// The texts of a map, once each is known.
pub(super) struct Said {
    pub(super) name: String,
    pub(super) description: String,
    pub(super) credit: String,
}

impl Said {
    /// Those that `asked` gives; else those of the map that is there, of the same graph; else the
    /// name of the graph's file, nothing, and the name of the file that it was read from.
    pub(super) fn of(
        asked: &Asked<'_>,
        there: Option<&Metadata>,
        file: &Container<MmapSource>,
    ) -> Self {
        let text = |given: Option<&str>, had: Option<&String>, else_: &dyn Fn() -> String| {
            let had = || had.cloned().unwrap_or_else(else_);
            given.map_or_else(had, str::to_owned)
        };
        let name = || {
            let name = asked.graph.file_name().unwrap_or_default();
            name.to_string_lossy().into_owned()
        };
        let source = || {
            let inputs = file.graph_record().unwrap_or_default().inputs;
            match &inputs[..] {
                [] => String::new(),
                [one] => one.name.clone(),
                [one, more @ ..] => format!("{} and {} more", one.name, more.len()),
            }
        };
        Self {
            name: text(asked.texts.name, there.map(|m| &m.name), &name),
            description: text(
                asked.texts.description,
                there.map(|m| &m.description),
                &String::new,
            ),
            credit: text(asked.texts.credit, there.map(|m| &m.attribution), &source),
        }
    }

    pub(super) fn are_of(&self, map: &Metadata) -> bool {
        let of = (&map.name, &map.description, &map.attribution);
        (&self.name, &self.description, &self.credit) == of
    }
}

/// The map file at `path`; `None` where there is no map that this version reads.
pub(super) fn there(path: &Path) -> Option<MapReader<FileSource>> {
    MapReader::open(FileSource::open(path).ok()?).ok()
}

/// Whether a map of `source` is what one of the whole graph whose identity is `graph` would be, with
/// pairs that count `weight`, but for its texts.
pub(super) fn is_current(source: &Source, graph: &[u8; 32], weight: &Weight) -> bool {
    source.is_of(graph) == Some(true)
        && source.weight.as_ref() == Some(weight)
        && source.engine == engine()
        && source.view.is_none()
}

#[cfg(test)]
mod tests {
    use everygraph_map::egmap::{LayoutKind, Origin, Step};

    use super::*;

    /// A map of another graph, of a part of this one, by another weight or of another version of the
    /// engine, whose choices may differ, is built again.
    #[test]
    fn a_map_is_current_where_the_same_engine_would_make_the_same_one() {
        let (graph, weight) = ([7; 32], Weight::Pairs);
        let source = Source {
            graph: Some(graph),
            nodes: 3,
            edges: 2,
            directed: false,
            view: None,
            hierarchy: Origin::Result {
                operation: "map".into(),
                column: None,
                key: None,
            },
            weight: Some(weight.clone()),
            layout: LayoutKind::NestedDiscs,
            engine: engine(),
            seed: 0,
        };
        assert!(is_current(&source, &graph, &weight));
        let others: [fn(&mut Source); 5] = [
            |of| of.graph = Some([8; 32]),
            |of| of.graph = None,
            |of| of.weight = Some(Weight::Events),
            |of| of.engine = "everygraph 0.0.0-before".into(),
            |of| of.view = Some(vec![Step::Edges("amount > 9".into())]),
        ];
        for (at, change) in others.into_iter().enumerate() {
            let mut other = source.clone();
            change(&mut other);
            assert!(!is_current(&other, &graph, &weight), "{at}");
        }
    }
}
