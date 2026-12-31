# The layout of a map tree: layout, version 2

A **layout** gives a disc to every region of a map tree (`eg-communities.md` § 6) and to
every node, one inside the other (ADR 0017). `crates/everygraph-map/src/layout/` writes and
reads it. It is a stored result of the graph file (`eg-container.md` § 6).

## 1. Names

The result is `results/layout/<key>` (operation `layout`, version 2). Its key holds the
parameter `tree`, the name of the map tree's result (`results/map/<key>`), with the
reserved `graph`, `version` and `deterministic`. The record's inputs name the parts of the
tree that the layout is a function of. Sections, all referring to the result's record:

| Section | Kind, type | Values |
|---|---|---|
| `<result>` | 10, `u64` | the regions `R` and the nodes `n` of the tree |
| `<result>/discs` | 10, `f32` | `3R` values: the centre `x`, `y` and the radius of each region, in the order of the tree |
| `<result>/radius` | 10, `f32` | `R` values: the radius of the nodes of each leaf; 0 for a region that is no leaf |
| `<result>/places` | 10, `f32` | `2n` values: the centre `x`, `y` of each node, in the order of the graph |

## 2. Frames

A disc is in the frame of the region that holds it: that region's disc is the unit disc,
centre `(0, 0)` and radius 1. The root's disc is `(0, 0, 1)`. A disc `(x, y, r)` in a
region whose disc on the map is `(X, Y, Z)` is `(X + Z·x, Y + Z·y, Z·r)` on the map.

## 3. Rules

Every stored value is finite. Of every value, taken exactly:

1. `0 < r ≤ 1` and `x² + y² ≤ (1 − r)²`: a disc is inside its parent's.
2. `(x − x')² + (y − y')² ≥ (r + r')²` for two children of one region, and for two nodes
   of one leaf: no two overlap.
3. `r²` of the children of a region are as their nodes, within `10⁻⁶` of their sum: a
   layout never says by an area what the counts do not.

`everygraph verify --deep` checks them for every layout of the file's graph whose map tree
is in the file; it lists the others as unchecked.

## 4. Decided here

- **The weights of a tree change only the strength of the links between regions.** The room for
  the pairs inside a leaf comes from the measure of the pairs (`eg-communities.md` § 7), which a
  file has before its layout: `internal` counts pairs only where each weighs 1.
- **A pair has no direction**, as in the map tree, and a loop is no pair. A node's place depends
  on the pairs inside its leaf, where a pair in one of the two lists is one. It also depends on
  the pairs that leave the leaf, with the places of the leaves they go to: they turn the leaf and
  draw the node toward them. There a pair that a directed graph has both ways counts twice.
- **A region is turned with all that is in it.** The frames are never turned: the discs of the
  children of a region hold its turn and that of every region around it. So a reader composes
  discs as in § 2 and needs no angle.
- **A leaf holds any number of nodes** (`eg-communities.md` § 6), with one radius.
- **Each disc is in the frame of its parent**, not of the map: the precision does not fall
  with the depth, and one subtree is laid out, stored and checked alone.
- **One radius for all the nodes of a leaf**: they are equal, so a copy for each node says
  nothing.
- **No seed and no option in the key**: the solver draws no random number. A change of the
  solver is a new version.
