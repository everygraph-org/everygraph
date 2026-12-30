# SPDX-License-Identifier: Apache-2.0 OR MIT
"""A program as a user types it, for the type checker of `tools/check_python_package.sh`: it runs nothing."""

from typing import assert_type

import everygraph as eg

g = eg.open("friends.eg")
assert_type(g.has_edge("ann", "bob"), bool)
assert_type(g.neighbors(["ann", "bob"], limit=10), eg.Table)
assert_type(g.khop("ann", k=2), eg.Table)
