# Governance

Who decides about Everygraph, who answers for it, and what changes when more people join.

## One maintainer

The project has **one owner and maintainer**, Vincenzo Imperati (GitHub `VincenzoImp`), who holds
the repository, the name, and every account and credential of the project, decides on what is
published, and answers for it.

## How decisions are made

- **Architecture and product:** each decision has a record in [docs/adr/](docs/adr/README.md),
  with its reasons, and changes only by a pull request that changes the record. The goal
  and the two guarantees of [docs/DESIGN.md](docs/DESIGN.md) change only with the owner.
- **What a person sees and types** is designed before it is built
  ([design/DECISIONS.md](design/DECISIONS.md)).
- **The work** is in the issues on GitHub, in the order of [docs/ROADMAP.md](docs/ROADMAP.md).
- **A change** reaches the `dev` branch by a pull request, reviewed and checked
  ([CONTRIBUTING.md](CONTRIBUTING.md)). `main` follows the newest commit of `dev` whose checks
  passed on every system.
- **Conduct** follows [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md). Its "community leaders" are the
  owner.

## Licences and contributions

Code is Apache-2.0 OR MIT; documentation and format specifications are CC BY 4.0
([LICENSE-DOCS](LICENSE-DOCS)). Contributors keep their copyright and license their
contribution under the same terms. There is no contributor licence agreement, so the licence
of existing code cannot become more restrictive without everyone who holds copyright in it.

Two commitments follow:

- **The format specifications are public and versioned,** so that other software can read
  what Everygraph writes without Everygraph.
- **No feature is held back for a paid edition.**

A change to these two is a decision with its own record.

## The name

The owner holds the rights in the name "Everygraph". They pass to a neutral home if the
project gets one.

## When more people join

- **Contributor:** anyone whose pull request was merged.
- **Reviewer:** a contributor with several substantial contributions to an area, invited to
  review there.
- **Maintainer:** a reviewer of some months, invited by the maintainers. Merges, and takes part
  in decisions, by consensus; without one, the owner decides.
- **Release rights** are the credentials to publish and to tag a release. The owner alone holds
  them today. The first maintainer who wants them gets them, so that a fix can be
  released when the owner is not there (#115).
- A maintainer who was away for a year becomes emeritus, and comes back by asking.

If the project gains users and contributors, it looks for a neutral home that holds the
name and the accounts: a fiscal sponsor or a foundation (#115).

Until then the project depends on one person. What limits the harm is that nothing is in one
person's head: the decisions, the plan and every check are in the repository and its issues.
