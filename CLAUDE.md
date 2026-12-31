# Everygraph

Every rule of the work is on one page, loaded here:

@docs/WORK.md

For who runs agents:

- A piece of work goes to an agent with its role (`.claude/agents/`: `writer`, `reviewer`), the number of its
  issue and a worktree. What a file says already is not repeated to it. Its report is a claim.
- The roles carry the model and the effort. A stronger model is only for what failed twice, and
  `docs/STATE.md` says why. An agent that is started only to fill a wait is waste.
- These files are read when a session starts: after a change of one, the session ends at its next quiet point.
