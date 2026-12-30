# SPDX-License-Identifier: Apache-2.0 OR MIT
# Written by tools/python_stubs.py from the registry: do not edit.
"""The operations of the registry as `Graph` methods (`_operations.py`)."""

from typing import Any, Literal

from ._graph import Node, Nodes, ProgressArg, Size
from ._plan import Plan
from ._table import Table

Op = dict[str, Any]
LISTING: dict[str, Op]

def is_weight(param: dict[str, Any]) -> bool: ...

class Operations:
    def pagerank(self, *, damping: float = 0.85, max_iter: int = 100, personalize: Nodes | None = None, precision: Literal["full", "low"] = "full", tol: float = 1e-06, weight: bool | str = True, memory: Size | None = None, threads: int | None = None, dry_run: bool = False, progress: ProgressArg = True, keep: bool = True, recompute: bool = False) -> Table | Plan:
        """The PageRank of each node, the scores summing to 1.

        Columns: `node`, `pagerank`.
            pagerank: the PageRank of the node

        `meta` has:
            iterations: the iterations run
            converged: whether the change fell below tol

        Parameters:
            damping: the probability of following an edge; between 0 and 1
            max_iter: iterations at most
            personalize: restart at these nodes only; such a result is not kept in the file
            precision: 64-bit or 32-bit state
            tol: stop when the sum of absolute changes is below it, not scaled by the number of nodes (unlike NetworkX); at least 0
            weight: a column of the edges, whose sum over a connected pair is its weight. True: the weight column that the graph was read with, or without one its number of edges. False: every connected pair counts 1

        The file of the graph keeps the result, and the same call reads it from there. With
        `keep=False` it is neither read nor kept; with `recompute=True` it is computed again,
        and takes the place of the one that is there.

        With `memory`, `threads`, `dry_run` and `progress` as every planned call.
        """

    def communities(self, *, method: Literal["leiden"] = "leiden", resolution: float = 1.0, objective: Literal["modularity", "cpm"] = "modularity", quality: Literal["low", "normal", "high"] = "normal", weight: bool | str = True, deterministic: bool = True, seed: int = 0, memory: Size | None = None, threads: int | None = None, dry_run: bool = False, progress: ProgressArg = True) -> Table | Plan:
        """The community of each node, by Leiden, direction ignored.

        Columns: `node`, `community`.
            community: the number of the node's community, from 0 in the order of each community's smallest node

        `meta` has:
            communities: the number of communities
            modularity: the modularity of the communities: at the resolution for modularity, at 1 for the Constant Potts Model
            iterations: the iterations run
            levels: the levels of the last iteration, from the nodes to the communities
            sweeps: the sweeps of local moving over the graph's lists, in every iteration
            weight_unit: each weight was rounded to a multiple of this; absent when every pair weighs 1

        Parameters:
            method: how the communities are found
            resolution: larger gives more, smaller communities; between 0 and 8191
            objective: what is maximized: modularity, or the Constant Potts Model
            quality: how good the communities are: low takes about half the time of normal and is a little less good, high takes about three times as long and is a little better
            weight: a column of the edges, whose sum over a connected pair is its weight. True: the weight column that the graph was read with, or without one its number of edges. False: every connected pair counts 1
            deterministic: the same communities at any thread count, for the same rows in the same order where the identifiers are text; false is faster and changes from run to run
            seed: seeds the visiting order, the sub-rounds and the ties; at least 0

        The file of the graph does not keep the result: the next call computes it again.

        With `memory`, `threads`, `dry_run` and `progress` as every planned call.
        """

    def bfs(self, source: Node, *, max_hops: int | None = None, direction: Literal["out", "in", "both"] = "out", memory: Size | None = None, threads: int | None = None, dry_run: bool = False, progress: ProgressArg = True) -> Table | Plan:
        """Hops from a node to every node.

        Columns: `node`, `distance`, `parent`.
            distance: hops from the source; null where unreachable
            parent: the earliest node in graph order one hop closer to the source; null at the source and where unreachable

        `meta` has:
            reached: the nodes reached
            hops: the largest distance reached

        Parameters:
            source: the node to search from
            max_hops: stop at this distance
            direction: the edges followed on a directed graph

        The file of the graph does not keep the result: the next call computes it again.

        With `memory`, `threads`, `dry_run` and `progress` as every planned call.
        """

    def components(self, *, strong: bool = False, memory: Size | None = None, threads: int | None = None, dry_run: bool = False, progress: ProgressArg = True, keep: bool = True, recompute: bool = False) -> Table | Plan:
        """The connected component of each node, numbered from 0 by decreasing size; of two of equal size, the one with the earlier node first.

        Columns: `node`, `component`.
            component: the number of the node's component, from 0 by decreasing size

        `meta` has:
            components: the number of components
            largest: the nodes of the largest component

        Parameters:
            strong: the strongly connected component of each node of a directed graph, numbered from 0 by decreasing size; of two of equal size, the one with the earlier node first

        With `strong=True`:
            Columns: `node`, `component`.
                component: the number of the node's strong component, from 0 by decreasing size

        The file of the graph keeps the result, and the same call reads it from there. With
        `keep=False` it is neither read nor kept; with `recompute=True` it is computed again,
        and takes the place of the one that is there.

        With `memory`, `threads`, `dry_run` and `progress` as every planned call.
        """

    def kcore(self, *, memory: Size | None = None, threads: int | None = None, dry_run: bool = False, progress: ProgressArg = True, keep: bool = True, recompute: bool = False) -> Table | Plan:
        """The core number of each node, direction ignored.

        Columns: `node`, `core`.
            core: the core number of the node

        `meta` has:
            largest_core: the largest core number

        The file of the graph keeps the result, and the same call reads it from there. With
        `keep=False` it is neither read nor kept; with `recompute=True` it is computed again,
        and takes the place of the one that is there.

        With `memory`, `threads`, `dry_run` and `progress` as every planned call.
        """

    def degrees(self, nodes: Nodes | None = None, *, weight: bool | str = True, memory: Size | None = None, threads: int | None = None, dry_run: bool = False, progress: ProgressArg = True) -> Table | Plan:
        """What is at each node: its distinct neighbours, its edges, and the sum of their weight; on a directed graph what comes in and what goes out.

        Columns: `node`, `weight`, `edges`, `degree`.
        On a directed graph: `node`, `in_weight`, `in_edges`, `in_degree`, `out_weight`, `out_edges`, `out_degree`, `degree`.
            weight: with a weight column, its sum over the edges at the node, a kept loop counted twice
            edges: where the edges of a pair repeat, the edges at the node, a kept loop counted twice
            degree: the distinct neighbours of the node, in either direction
            in_weight: with a weight column, its sum over the edges into the node
            in_edges: where the edges of a pair repeat, the edges into the node
            in_degree: the distinct neighbours that have an edge to the node, when the file holds the in-lists
            out_weight: with a weight column, its sum over the edges out of the node
            out_edges: where the edges of a pair repeat, the edges out of the node
            out_degree: the distinct neighbours that the node has an edge to
        What the words in these names count:
            degree: distinct neighbours
            edges: each edge
            weight: the sum of the weight column

        Parameters:
            nodes: the nodes given, in that order; every node when left out
            weight: a column of the edges, whose sum at each node is a column of the result. True: the weight column that the graph was read with, if it has one. False: no column is read

        The file of the graph does not keep the result: the next call computes it again.

        With `memory`, `threads`, `dry_run` and `progress` as every planned call.
        """

    def triangles(self, *, use_direction: bool = False, memory: Size | None = None, threads: int | None = None, dry_run: bool = False, progress: ProgressArg = True, keep: bool = True, recompute: bool = False) -> Table | Plan:
        """The triangles through each node and its clustering coefficient, direction ignored.

        Columns: `node`, `triangles`, `clustering`.
            triangles: the triangles through the node
            clustering: the fraction of the pairs of the node's neighbours that are joined; 0 below two neighbours

        `meta` has:
            triangles_total: the triangles of the graph
            transitivity: the fraction of the paths of two edges that a third edge closes

        Parameters:
            use_direction: the clustering coefficient of each node of a directed graph, by the arcs among its neighbours (LDBC Graphalytics)

        With `use_direction=True`:
            Columns: `node`, `clustering`.
                clustering: the arcs among the node's neighbours in either direction, over their ordered pairs; 0 below two neighbours
            `meta` has none of the facts above.

        The file of the graph keeps the result, and the same call reads it from there. With
        `keep=False` it is neither read nor kept; with `recompute=True` it is computed again,
        and takes the place of the one that is there.

        With `memory`, `threads`, `dry_run` and `progress` as every planned call.
        """

    def neighbors(self, nodes: Nodes, *, direction: Literal["out", "in", "both"] = "out", limit: int = 100000) -> Table:
        """The neighbours of a node, and what joins it to each.

        Columns: `node`, `neighbor`, `edges`, `weight`, `first`, `last`.
            node: the node asked about
            neighbor: a neighbour of the node
            edges: the number of edges of the pair
            weight: the sum of the weight over the edges of the pair, under its own name
            first: the first time of the edges of the pair
            last: the last time

        Parameters:
            nodes: one node, or several: a column `node` then says whose neighbour each row is
            direction: the edges that are followed: those that leave the node, those that reach it, or both
            limit: the most rows of each node: those with the highest weight, or without one the most edges; at least 1
        """

    def khop(self, node: Node, *, k: int, direction: Literal["out", "in", "both"] = "out", limit: int = 100000, timeout: float = 10.0) -> Table:
        """The nodes within some hops of a node, nearest first.

        Columns: `node`, `distance`.
            node: a node within reach
            distance: its hops from the node asked about

        `meta` has:
            nodes: the nodes within reach
            within: the most hops asked for

        Parameters:
            node: the node to start from
            k: the most hops
            direction: the edges that are followed: those that leave the node, those that reach it, or both
            limit: the most rows, the first ones; at least 1
            timeout: the most seconds that it takes; at least 0
        """

    def has_edge(self, source: Node, target: Node) -> bool:
        """Whether a node has an edge to another.

        Columns: `has_edge`.
            has_edge: whether the first node has an edge to the second

        Parameters:
            source: the node that the edge leaves
            target: the node that it reaches
        """

    def common_neighbors(self, a: Node, b: Node, *, limit: int = 100000) -> Table:
        """The neighbours that two nodes share, in either direction.

        Columns: `neighbor`, `edges_a`, `edges_b`.
            neighbor: a neighbour of both nodes
            edges_a: the edges between it and the first, in either direction
            edges_b: the edges between it and the second, in either direction

        Parameters:
            a: a node
            b: the other node
            limit: the most rows, the first ones; at least 1
        """

    def edges_between(self, a: Nodes, b: Nodes, *, limit: int = 100000) -> Table:
        """The edges that join two nodes, or two sets of nodes.

        Columns: `source`, `target`, `edges`, `weight`, `first`, `last`.
            source: the pair's first node
            target: its second node
            edges: the number of edges of the pair
            weight: the sum of the weight over the edges of the pair, under its own name
            first: the first time of the edges of the pair
            last: the last time

        Parameters:
            a: a node, or a set of nodes
            b: the other node, or the other set
            limit: the most rows: those with the highest weight, or without one the most edges; at least 1
        """
