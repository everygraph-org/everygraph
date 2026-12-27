#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0 OR MIT
"""lines_ref.py: the format of ADR 0042, written from its specification alone (a comment of #1049), in plain Python: write, check, read.

lines_ref.py example            the worked example, with its bytes
lines_ref.py edges [SEED]       graphs with sizes at the edges: write, open, read each list; damage; parts
lines_ref.py store GRAPH STORE  the bytes of the trial against this writer's"""
import random, struct, sys
LINE, SHORT, LONG, HEAD, FLAGS = 48, 15, 0x80, 64, 0
M = 1 << 32
class Damaged(Exception): pass

# ---- The record of a long list: Stream VByte, as in docs/spec/eg-adjacency.md § 1
def record(v, x):
    t = (x[0] - v + M // 2) % M - M // 2
    words = [2 * t if t >= 0 else -2 * t - 1] + [b - a - 1 for a, b in zip(x, x[1:])]
    size = [max(1, (w.bit_length() + 7) // 8) for w in words]
    control = bytearray((len(x) + 3) // 4)
    for i, s in enumerate(size): control[i // 4] |= s - 1 << 2 * (i % 4)
    return bytes(control) + b''.join(w.to_bytes(s, 'little') for w, s in zip(words, size))
def unrecord(b, v, d):  # the list, and the bytes it took
    at, x = (d + 3) // 4, []
    for i in range(d):
        s = (b[i // 4] >> 2 * (i % 4) & 3) + 1
        if at + s > len(b): raise Damaged('a record passes its end')
        w = int.from_bytes(b[at:at + s], 'little'); at += s
        x.append((v + (w >> 1 ^ -(w & 1))) % M if i == 0 else (x[-1] + w + 1) % M)
    return x, at

# ---- The writer
def differences(v, x): return [(t - v + M // 2) % M - M // 2 for t in x]
def width(v, x):  # from the exact differences of the first and the last entry; 4 when none holds them
    return next((w for w in (1, 2, 3) if x[0] - v >= -(1 << 8 * w - 1) and x[-1] - v < 1 << 8 * w - 1), 4)
class Writer:
    """Takes the lists one by one. Beside what is written it holds one line: 48 node bytes, the
    bytes of its short lists (at most 2,880) and the items of its long ones (at most 48)."""
    def __init__(self): self.n = self.entries = self.start = self.held = 0; self.lines, self.table, self.data = [], [], bytearray(); self.fresh()
    def fresh(self): self.codes, self.short, self.items, self.start = bytearray(LINE), bytearray(), [], self.entries
    def push(self, x):
        v = self.n
        if len(x) > SHORT: self.long(len(x), record(v, x))
        elif x:
            w = width(v, x); self.few(len(x), w, b''.join((t % (1 << 8 * w)).to_bytes(w, 'little') for t in differences(v, x)))
        else: self.next(0)
    def long(self, d, rec):
        self.codes[self.n % LINE] = LONG
        self.items.append(((self.items[-1][0] if self.items else 0) + d, len(self.data))); self.data += rec; self.next(d)
    def few(self, d, w, b): self.codes[self.n % LINE] = d << 2 | w - 1; self.short += b; self.next(d)
    def next(self, d):
        self.n += 1; self.entries += d; self.held = max(self.held, len(self.short))
        if self.n % LINE == 0: self.close()
    def close(self):
        place = len(self.data); items = [(e, place - at) for e, at in self.items]
        wide = bool(items) and (items[-1][0] >= 1 << 16 or items[0][1] >= 1 << 16)
        self.lines.append(line(place, self.start, len(self.table), wide, self.codes))
        for e, s in items: self.table += [e % M, e >> 32, s % M, s >> 32] if wide else [e | s << 16]
        self.data += self.short; self.fresh()
    def finish(self):
        if self.n % LINE: self.close()
        self.lines.append(line(len(self.data), self.entries, len(self.table), False, bytes(LINE)))
        head = struct.pack('<8sIIQQQQ16x', b'EGADJIDX', 2, FLAGS, self.n, self.entries, len(self.data), len(self.table))
        return head + b''.join(self.lines) + struct.pack(f'<{len(self.table)}I', *self.table), bytes(self.data)
def write(lists):
    w = Writer()
    for x in lists: w.push(x)
    return w.finish()
def line(start, entry, item, wide, codes):
    assert start < 1 << 48 and entry < 1 << 47 and item < M
    return struct.pack('<QQ', start | (item & 0xFFFF) << 48, entry | wide << 47 | item >> 16 << 48) + bytes(codes)

def write_parts(lists, cuts):
    """The same bytes from workers that each take the nodes between two cuts, at any node: a worker
    gives its whole lines as they are, and of the line at each end the long records and the short
    lists apart; the one that joins them holds one line."""
    index_lines, table, data, entries, n = [], [], bytearray(), 0, len(lists)
    open_ = Writer()
    for a, b in zip([0, *cuts], [*cuts, n]):
        first, last = min(b, -(-a // LINE) * LINE), max(a, b // LINE * LINE)
        if first >= last: first = last = b
        whole = Writer(); whole.n = first
        for v in range(first, last): whole.push(lists[v])
        for v in range(a, first): open_.push(lists[v])          # the end of a line that is open
        assert last == first or open_.n % LINE == 0
        # Whole lines: only their three starts are added to.
        for l in whole.lines:
            p, e = struct.unpack_from('<QQ', l)
            item = (p >> 48 | e >> 48 << 16) + len(open_.table)
            open_.lines.append(line(p % (1 << 48) + len(open_.data), e % (1 << 47) + open_.entries, item, e >> 47 & 1, l[16:]))
        open_.table += whole.table; open_.data += whole.data; open_.entries += whole.entries; open_.n = last if last > first else open_.n
        if last > first: open_.fresh()
        for v in range(last, b): open_.push(lists[v])           # the start of the next line
    return open_.finish()

# ---- The reader: every check at open, then what a list's own bytes can show
class Lines:
    def __init__(self, index, data):
        def need(ok, what):
            if not ok: raise Damaged(what)
        need(len(index) >= 128, 'length')
        magic, version, flags, self.n, entries, bytes_, items = struct.unpack_from('<8sIIQQQQ', index)
        need(magic == b'EGADJIDX' and version == 2 and flags == 0 and index[48:64] == bytes(16) and self.n < M, 'header')
        L = -(-self.n // LINE)
        need(len(index) == HEAD + 64 * (L + 1) + 4 * items, 'length')
        need(len(data) == bytes_, 'data length')
        self.data, self.lines = data, []
        for l in range(L + 1):
            a, b = struct.unpack_from('<QQ', index, HEAD + 64 * l)
            self.lines.append((a % (1 << 48), b % (1 << 47), a >> 48 | b >> 48 << 16, b >> 47 & 1, index[HEAD + 64 * l + 16:HEAD + 64 * l + 64]))
        self.table = struct.unpack_from(f'<{items}I', index, HEAD + 64 * (L + 1))
        need(self.lines[0][1:3] == (0, 0), 'first line')
        need(self.lines[L] == (bytes_, entries, items, 0, bytes(LINE)), 'last line')
        at = 0                                                   # where the data of the line start
        for l in range(L):
            place, e, item, wide, codes = self.lines[l]; e1, item1 = self.lines[l + 1][1:3]
            here = f'nodes {LINE * l}..{min(self.n, LINE * l + LINE)}: '
            need(all(c == 0 or 4 <= c < 64 or c == LONG for c in codes), here + 'node byte')
            need(not any(codes[max(0, self.n - LINE * l):]), here + 'node byte past the last node')
            short = sum((c >> 2) * ((c & 3) + 1) for c in codes if c < LONG); few = sum(c >> 2 for c in codes if c < LONG)
            longs = sum(c == LONG for c in codes)
            need(item1 == item + longs * (4 if wide else 1) and item1 <= items, here + 'table')   # before an item is read
            end = 0
            got = [self.item(l, j) for j in range(longs)] + [(None, 0)]
            need(place >= at and got[0][1] == place - at, here + 'start of the long lists')
            for (x, s), (_, s1) in zip(got, got[1:]):
                d = x - end; c = (d + 3) // 4
                need(SHORT < d < M, here + 'degree of a long list')
                need(d + c <= s - s1 <= 4 * d + c, here + 'length of a long list')
                end = x
            need(bool(wide) == (longs > 0 and (end >= 1 << 16 or place - at >= 1 << 16)), here + 'width of the table')
            need(e1 == e + few + end, here + 'entries')
            at = place + short
        need(at == bytes_, 'data length')
    def item(self, l, j):
        item, wide = self.lines[l][2:4]
        if wide: a, b, c, d = self.table[item + 4 * j:item + 4 * j + 4]; return a | b << 32, c | d << 32
        x = self.table[item + j]; return x & 0xFFFF, x >> 16
    def entry(self, v):
        l, i = divmod(v, LINE); codes = self.lines[l][4][:i]; j = codes.count(LONG)
        return self.lines[l][1] + sum(c >> 2 for c in codes if c < LONG) + (self.item(l, j - 1)[0] if j else 0)
    def list(self, v):
        l, i = divmod(v, LINE); at, _, _, _, codes = self.lines[l]; c = codes[i]
        if c < LONG:
            p = at + sum((c >> 2) * ((c & 3) + 1) for c in codes[:i] if c < LONG); w = (c & 3) + 1
            assert p + w * (c >> 2) <= len(self.data)
            x = [(v + int.from_bytes(self.data[p + w * k:p + w * k + w], 'little', signed=True)) % M for k in range(c >> 2)]
        else:
            j = codes[:i].count(LONG); end, s = self.item(l, j); d = end - (self.item(l, j - 1)[0] if j else 0)
            stop = at - (self.item(l, j + 1)[1] if j + 1 < codes.count(LONG) else 0)
            assert 0 <= at - s <= stop <= len(self.data)
            x, k = unrecord(self.data[at - s:stop], v, d)
            if k != stop - at + s: raise Damaged(f'node {v}: a record ends before its end')
        if any(a >= b for a, b in zip(x, x[1:])): raise Damaged(f'node {v}: the list does not increase')
        return x

def same(lists):
    index, data = write(lists); r = Lines(index, data); e = 0
    for v, x in enumerate(lists):
        assert r.list(v) == x and r.entry(v) == e, v
        e += len(x)
    assert r.entry(len(lists)) == e
    for _ in range(3):
        cuts = sorted(random.randrange(len(lists) + 1) for _ in range(random.randrange(1, 5)))
        assert write_parts(lists, cuts) == (index, data), cuts
    return index, data

def example():
    lists = [[1, 2], [], [0, 300], list(range(10, 26)), [4], [70000], [M - 1]]
    index, data = same(lists)
    print('index', len(index), 'data', len(data), 'today', sum(len(record(v, x)) for v, x in enumerate(lists) if x))
    for a, b, what in ((0, 64, 'header'), (64, 80, 'line 0'), (80, 128, 'its nodes'), (128, 144, 'last line'), (144, 192, 'its nodes'), (192, 196, 'table')): print(f'{a:4d} {what:10s}', index[a:b].hex(' '))
    print('data', data.hex(' '))

def edges(seed):
    r = random.Random(seed); graphs = damaged = refused = equal = other = 0
    degrees = [0, 0, 1, 1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 63, 64, 65]
    spans = [s + e for s in (0, 1 << 7, 1 << 15, 1 << 23, 1 << 31) for e in (-1, 0, 1)]
    def lst(v, d):
        x = set()
        while len(x) < d:
            k = r.random()
            x.add((v + r.choice((1, -1)) * r.choice(spans) if k < .4 else v + r.randrange(-300, 300) if k < .8 else r.choice((0, 1, M - 1, M - 2, r.randrange(M)))) % M)
        return sorted(x)
    for n in (0, 1, 2, 47, 48, 49, 95, 96, 97, 200):
        for kind in range(6):
            pick = [lambda: 0, lambda: 1, lambda: 15, lambda: 16, lambda: r.choice(degrees), lambda: r.choice((0, 15, 16))][kind]
            lists = [lst(v, pick()) for v in range(n)]
            index, data = same(lists); graphs += 1
            if n > 97: continue
            for k in range(0, 8 * len(index), 1 if len(index) < 400 else 7):
                bad = bytearray(index); bad[k // 8] ^= 1 << k % 8; damaged += 1
                try: got = Lines(bytes(bad), data); got = [got.list(v) for v in range(n)]
                except Damaged: refused += 1; continue
                if got == lists: equal += 1
                else: other += 1
    # The width of the table: 65,535 and 65,536 entries or bytes in a line.
    for d in (65535, 65536): same([[], list(range(d)), [7]]); graphs += 1
    for d in (30000, 34952, 34953, 52428, 52429): same([[5], [300 * i for i in range(d)], list(range(20))]); graphs += 1
    print(f'{graphs} graphs equal; {damaged} indexes with one bit changed: {refused} refused, {equal} read the same lists, {other} read other lists; no read outside the data')

def store(graph, st):
    import array
    off = array.array('Q', open(graph + '/offsets.u64', 'rb').read()); t = array.array('I', open(graph + '/targets.u32', 'rb').read())
    index, data = write([t[a:b].tolist() for a, b in zip(off, off[1:])])
    one = open(st + '/lines', 'rb').read() + open(st + '/lines.table', 'rb').read()
    print(graph.split('/')[-1], 'index', index[64:] == one, 'data', data == open(st + '/lines.data', 'rb').read(), len(index), len(data))

if __name__ == '__main__':
    a = sys.argv[1:]
    {'example': example, 'edges': lambda s='1': edges(int(s)), 'store': store}[a[0]](*a[1:])
