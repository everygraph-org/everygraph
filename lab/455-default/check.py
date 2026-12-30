"""The last check: the rule on seeds 31 to 51, the spread of the best reference 2.7 of its standard deviations.
    check.py ROWS..."""
import sys, statistics as st, numpy as np, matrix as m
from itertools import combinations
from both import fam
def p(a, b):
    """The exact two-sided permutation test of the means."""
    x = np.array(a + b); s = x.sum(); d = abs(st.mean(a) - st.mean(b)); n = len(b)
    c = np.fromiter((i for t in combinations(range(len(x)), n) for i in t), np.int8).reshape(-1, n)
    t = x[c].sum(1)
    return float((abs(t / n - (s - t) / len(a)) >= d - 1e-12).mean())
if __name__ == "__main__":
    rows = m.load(sys.argv[1:]); med = st.median
    for g in rows:
        tool, b = max(m.refs[g].items(), key=lambda t: st.mean(t[1])); b = b[:7]; spread = 2.7 * st.stdev(b)
        print(f"{g} ({fam.get(g)}), best {tool} {st.mean(b):.6f}, spread {spread*1e5:.2f}")
        for v, s in rows[g].items():
            seeds = [x for x in s if x >= 31]; q = [s[x]["modularity"] for x in seeds]
            gap = st.mean(b) - st.mean(q); base = rows[g]["0"]; both = [x for x in seeds if x in base]
            r = lambda f: med(f(s[x]) / f(base[x]) for x in both)
            print(f"   {v:6} n {len(q):2} gap {gap*1e5:8.2f} {'FAILS' if gap > max(spread, 1e-9) else 'ok   '} p {p(q, b):.4f} instr {r(lambda x: x['instructions']):5.2f} time {r(lambda x: min(x['seconds_all'])):5.2f} peak {r(lambda x: x['peak_reserved']):5.2f} ({med(s[x]['peak_reserved'] for x in seeds)/1e6:.0f} MB) levels {med(len(s[x]['level_sizes']) for x in seeds):.0f} comm {med(s[x]['communities'] for x in seeds):.0f} <10 {med(s[x]['small'] for x in seeds):.0f}")
