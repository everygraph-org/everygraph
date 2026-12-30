# SPDX-License-Identifier: Apache-2.0 OR MIT
"""Lines of code, without blank lines and comments, between `// count: NAME` and `// end`."""

import sys

for path in sys.argv[1:]:
    name, lines, long = None, 0, 0
    for line in open(path, encoding="utf-8"):
        text = line.strip()
        if text.startswith("// count: "):
            name, lines, long = text.removeprefix("// count: "), 0, 0
        elif text == "// end" and name:
            print(f"{lines:4} {name}" + (f" ({long} over 100 columns)" if long else ""))
            name = None
        elif text and not text.startswith("//"):
            lines += 1
            long += len(line.rstrip("\n")) > 100
