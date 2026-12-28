# SPDX-License-Identifier: Apache-2.0 OR MIT
"""`Plan`: what an operation would do and cost, or why it cannot, made by the engine's
planner before any work. Its text is the step table."""

from __future__ import annotations

import json
import types
from collections.abc import Mapping
from typing import Any


class Plan:
    """What `g.explain(...)` and `dry_run=True` return. A value: making it ran nothing
    and wrote nothing. A plan that does not fit is still a plan: `fits` is `False` and
    `refusal` holds what the exception would have said::

        >>> g.explain("pagerank", memory="4GB")
        >>> g.pagerank(memory="4GB", dry_run=True).fits
    """

    __slots__ = ("_doc", "_text")

    def __init__(self, document: str, text: str) -> None:
        self._doc = json.loads(document)
        self._text = text

    @property
    def operation(self) -> str:
        """The operation planned."""
        return self._doc["operation"]

    @property
    def fits(self) -> bool:
        """Whether it can run within its budget."""
        return self._doc["fits"]

    @property
    def estimate(self) -> Mapping[str, object]:
        """`peak_memory_bytes`, `scratch_bytes` and `output_bytes`, each a value with its
        range and basis; never a time."""
        return types.MappingProxyType(self._doc["estimate"])

    @property
    def measured(self) -> Mapping[str, object] | None:
        """After a run, what the run that made the kept result measured on this machine:
        `passes`, `bytes_read`, `read_bytes_per_second`, `compute_seconds_per_gb`,
        `fixed_seconds`, `elapsed_seconds` and `changes`, each `None` when it was not
        measured; `None` before a run."""
        measured = self._doc.get("measured")
        return None if measured is None else types.MappingProxyType(measured)

    @property
    def refusal(self) -> Mapping[str, object] | None:
        """The error document of a plan that does not fit, else `None`."""
        refusal = self._doc["refusal"]
        return None if refusal is None else types.MappingProxyType(refusal)

    def to_dict(self) -> dict[str, Any]:
        """The plan document, as `everygraph explain … --json` prints it."""
        return json.loads(json.dumps(self._doc))

    def __repr__(self) -> str:
        return self._text

    def __str__(self) -> str:
        return self._text

