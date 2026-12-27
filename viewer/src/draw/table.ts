// SPDX-License-Identifier: Apache-2.0 OR MIT
// Written by design/system/tools/widths.mjs from the fonts of design/system/fonts: run it
// again after a change of them. `--check` fails when this file differs.

/** The width of every character of JetBrains Mono, in thousandths of the font size. */
export const MONO = 600;

/**
 * A line for each run of characters that Inter has: the first one, and their widths at the
 * weight 400 or 600, the wider one, in thousandths of the font size. Numbers of base 36.
 */
export const INTER = `
0 ga
w 7u 8y ej hw i3 rx if 92 ae ae f0 ip 8v cy 8v aj ic br hc hp ij h1 hs g1 ht hs 8v 96 ip ip ip f4 rs k8 ic kh k3 gu gf ku kq 7p g4 jk fq pn l4 ld hy lh i5 i3 id kp k8 sd k0 ju i5 ae aj ae de d2 9s fz hd g7 hd gg at he h1 7a 7a fu 7a p1 h0 gx hd hd b1 fa 9u h1 gb nc ft gd fq cn 9z cn ip
4g 7u 8y g7 hi ku fo 8s ft h0 pf ct hn ip
4u ij da cr ip cm cw 9s h3 gr 8v 99 90 dk hn n4 o6 p8 f4 k8 k8 k8 k8 k8 k8 s6 kh gu gu gu gu 7p 7p 7p 7p kw l4 ld ld ld ld ld ip ld kp kp kp kp ju ia hw fz fz fz fz fz fz pi g7 gg gg gg gg 7a 7a 7a 7a gi h0 gx gx gx gx gx ip gx h1 h1 h1 h1 gd hd gd k8 fz k8 fz k8 fz kh g7 kh g7 kh g7 kh g7 k3 kk kw hd gu gg gu gg gu gg gu gg gu gg ku he ku he ku he ku he kq h1 m5 h1 7p 7a 7p 7a 7p 7a 7p 7a 7p 7a nt ej g4 7a jk fu fr fq 7a fq 7a fq ah fx bn gq 7a l4 h0 l4 h0 l4 h0
96 l4 h0 ld gx ld gx ld gx s6 rs i5 b1 i5 b1 i5 b1 i3 fa i3 fa i3 fa i3 fa id 9u id bo id 9u kp h1 kp h1 kp h1 kp h1 kp h1 kp h1 sd nc ju gd ju i5 fq i5 fq i5 fq 9b hd n4 i9 hd n0 kd kh kh gu kw ov i9 hd gz gu ku hp gf c6 ku jj r0 8a 9w jq fu 7a il q1 l4 h1 ld li gv pb jk mp hd ku i3 fa i7 h0 9u je 9r id km hy li i8 l5 jk i5 fq j3 j3 hq fn hc hf h0 fo ib 7z ak 7a 8y
cl zs x2 vu n0 ej 117 sd oa k8 fz 7p 7a ld gx kp h1 kp h1 kp h1 kp h1 kp h1 gg k8 fz k8 fz s6 pi ku j0 ku he jk fu ld gx ld gx j3 hq 7a 127 zs x2 ku he v7 jl l4 h0 k8 fz s6 pi ld gx k8 fz k8 fz gu gg gu gg 7p 7a 7p 7a ld gx ld gx i5 b1 i5 b1 kp h1 kp h1 i3 fa id 9u i9 fo kq h1 i9 lp i8 i8 i5 fq k8 fz gu gg ld gx ld gx ld gx ld gx ju gd bm ld ce 7a py py k8 kh g7 gj id fa fq fo fo iq kx ku gu gg h8 7a lf hd ih b1 jj gd fz hd hd ha fn
gm hd hd fn gg lz fb fb kp g2 7a he he fo hq k4 h1 h0 h0 7a 8a a8 7a cu 7a j2 p1 p1 p1 h0 h0 hr gx me oq jm b1 ai b1
hq a3 a3 fu fu fa an an
hy fb 9u 9r ik i8 fp gb nc gd fx fq
ia hq i5 fn fn fn fn ld fx g2 h1 gz bq fu dj hd fn fn va s4
iu mk if nh ow lq le ef f2 ij ik cm d5 60 8h 7w ah d2 gn cc 6x dq 7y 86 7y 4l 4w d5 d5 eg eg d2 d2 cd cd 5d d9 ag ah 5d da ah ag 7y 7y 4l 4w al al al 98 bh 7l 9j 7i e1 ev 7y ai d3 5z bc bt d2 aj aj aj aj aj bu bv eg d4 dy ai ai ai ai 92 ah fz fz d3 8v 99 99 99 99 d4 d4 ef 0 0 0 0 0
li 0 0 0 0 0
lo 0
lr 0
lv 0
lx 0
m3 0
mb 7l
me 0 0 0
mk 0
mv 0 0
n6 0 0
na 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0
ok 7w 7y l4
oq 7y g7 g7 g7 96 g4
p0 8u jm k8 8v lk ph cg
p8 p1
pa py p7 8a k8 ic g6 k3 gu i5 kq ld 7p jk k8 pn l4 it ld kq hy
pv j8 id ju oq k0 oq lm 7p ju j1 fb h1 8a h0 j1 gt gb gn fb em h1 hd 8a fr il h3 gu fj gx hg hd g6 hv ds h0 lh gf ml mx 8a h0 gx h0 mx jk ia i9 jd ow jd k9 os fr
rg gk ex
s0 ku ia g7 7a ld d2 d2
s9 kh pn
sc hd kh kh kh gu gu np g6 kh i3 7p 7p g4 v1 va os jk l4 ip k6 k8 hz ic g6 np gu sp hp l4 l4 jk ku pn kq ld kq hy kh id ip n6 k0 kw jm r7 ru my p7 ib kh sq i5 fz gt fx cg hy gg nj e7 h1 h1 fu gj m6 gz gx gt hd g7 ds gd ks ft hp gi nk o7 ij ls g4 g7 nv fu gg gg h1 cg g7 fa 7a 7a 7a q2 pg h1 fu h1 gd gt qf nt jk hn rf mm k8 g9 r2 mm oa ka wj rt fn ex oq ml ld gx kk gy kk gy 11p wr
w0 jw g4 i9 0 0 0 0 0 0 0 l4 h1 jk hn i3 gz g6 cg g6 cg id fn tj ob hp e7 kn gm ji h6
ww o7 i9 le hm rr jf v6 py si mr kh g7 id ds ju gb ju gb ku gm q3 ja k9 h5 jm gi jm h1 oa kl oa kl 7p sp nj j7 gz ku gj kq gz kq gz k9 h5 pn m6 7a k8 fz k8 fz s6 pi gu gg ks gg ks gg sp nj hp e7 hq hq l4 h1 l4 h1 ld gx ld gx ld gx kh g7 ip gd ip gd ip gd jm gi g6 cg p7 ls gz cg l5 ev k0 ft
10v h6
2tb ic
5q8 fy
5ql m6
5qz ds
5s3 bl
5s7 ck ck by
5sd cl
5sf bl hv
5si c7
5sm ck 7e cm
5sr c9
5sy 5z 8h cm c9
5uk br
5uo 84
5vf bl
5vj d3 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0
5x8 0 0 0 0 k8 fz ic hd ic hd ic hd kh g7 k3 hd k3 hd k3 hd k3 hd k3 hd gu gg gu gg gu gg gu gg gu gg gf at ku he kq h1 kq h1 kq h1 kq h1 kq h1 7p 7a 7p 7a jk fu jk fu jk fu fq 7a fq 7a fq 7a fq 7a pn p1 pn p1 pn p1 l4 h0 l4 h0 l4 h0 l4 h0 ld gx ld gx ld gx ld gx hy hd hy hd i5 b1 i5 b1 i5 b1 i5 b1 i3 fa i3 fa i3 fa i3 fa i3 fa id 9u id 9u id 9u id 9u kp h1 kp h1 kp h1 kp h1 kp h1 k8 gb k8 gb sd nc sd nc sd nc sd nc sd nc k0 ft k0 ft ju gd i5 fq i5 fq i5 fq h1 9u nc gd fz 9b
61p ag k1 gx k8 fz k8 fz k8 fz k8 fz k8 fz k8 fz k8 fz k8 fz k8 fz k8 fz k8 fz k8 fz gu gg gu gg gu gg gu gg gu gg gu gg gu gg gu gg 7p 7a 7p 7a ld gx ld gx ld gx ld gx ld gx ld gx ld gx li gv li gv li gv li gv li gv kp h1 kp h1 km hy km hy km hy km hy km hy ju gd ju gd ju gd ju gd nx ib gz h0 kt i8 j1 j1 j1 j1 j1 j1 j1 j1 ku kz po q4 ps q3 n9 nh fb fb fb fb fb fb
654 lw m4 qu ra qy r9
65c h1 h1 h1 h1 h1 h1 h1 h1 ps q0 uq v7 uu v6 sb sj 8a 8a 8a 8a 8a 8a 8a 8a cr cz hq i5 hu i4 fa fi gx gx gx gx gx gx
66g pd pk ub ur uf uq
66o h0 h0 h0 h0 h0 h0 h0 h0
66x qh
66z vn
671 vm
673 sz mx mx mx mx mx mx mx mx pi pq uh ux ul uw s1 s9 j1 j1 fb fb h1 h1 8a 8a gx gx h0 h0 mx mx
680 j1 j1 j1 j1 j1 j1 j1 j1 ku kz po q4 ps q3 n9 nh h1 h1 h1 h1 h1 h1 h1 h1 ps q0 uq v7 uu v6 sb sj mx mx mx mx mx mx mx mx pi pq uh ux ul uw s1 s9 j1 j1 j1 j1 j1
69i j1 j1 k8 k8 k8 l3 k8 68 7y 68 dw ch h1 h1 h1
69y h1 h1 kl lk oh ph kq 9t aw 8y 8a 8a 8a 8a
6ae 8a 8a 7p 7p bh cg
6al a9 b4 8y h0 h0 h0 h0 hd hd h0 h0 ju ju lv py nl jm jm 4v
6b6 mx mx mx
6ba mx mx ld p1 nw p7 lm 8u 68
6bk fm v0 dw rs 9a 6y 4n i1 8v 52 2j 0
6c0 bq bq i1 dw rs rs ex d1 86 86 7l 86 e3 dy dc dy fd fd fn fn 8v hq ql 8v
6cv 52 124 1cb 76 e9 lc 76 e9 lc ee bk bk kx hv f1 f1 nb nb d2 ku fn 5p ae ae u7 o1 o1 cs gr gs gs f0 96 n9 fo m2 ku nb ie
6dz sf
6e7 83
6eo dg 5z
6es db cv cx bm d3 cx cp cq cp 7w 7w cm dg 90 cm cw db cv cx bm d3 cx cp cq cp 7w 7w
6fk bl by c7 bt d3 cm bl 5z hv cm ck bc 7e
6g0 ku kh ka gz hi nz le rr w4 s4 oo hd iv lf id 13y
6gh jf ku k8 jk kh
6go id fm hg
6gs ku k9 ku ic dy
6hn 0 0 12m 12d
6i0 0
6i8 0
6io rt rf
6ir ws
6it rv t7
6ix t3
6j7 dj
6ja uj pf
6ji ki i6 ha k9 hj
6jq lm
6ju jk k8
6jy ia
6k2 gf
6kb le
6kt pz
6kw p0 oo we or rh or ri qv rk oo r4 on qr r3 nm dw 7p fe n3 rx k8 rx zm 17a rp k0 rp zd fq kh k3 pn 7q ej lt nl fi m4 uv 124 n3 fp n3 uc 7a g7 hj p1
6mb jk fn ku oq
6mh rk
6mo qj oi qj oi 119 nm lp lp lp lp
6nd w2 w2
6nk rw rw
6nn rw oc rw
6nu qj qj
6og qj
6oi qj
6ok 119
6ou he he
6p0 sv sv
6p3 ty
6p6 ty
6pu ia
6px j4 k3
6q7 kw
6q9 jl ip
6qi i8
6qm qu
6qz an
6ra 8v
6rs ip
6sg ip
6sk ip ip
6tx 12m 12m 12m 12m
6wz m5 m5 m5
6xk rt
6xx sf xs su
6y3 xs
70g m4
70n sf
70r qj
72m rw o0
74z ku
76o 12m 12m 12m 12m 12m 12m 12m 12m 12m
792 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m
7ai 12m
7fk pf pf pf
7fu fn
7g2 sr sr
7g6 q5 q5
7ga q5 q5 sr sr
7gg q5 q5
7gk q5 q5 te te
7gq g8 pf
7gv pf
7hi fn
7hr 12m
7i8 tp
7id t1 t1
7jw tp
7kx sf
7l1 sf
7l6 lo rl
7mo si
7pv ol
7pz on
7rq te
7s4 sf
7sw 12m 12m 12m 12m 12m 12m 12m 12m 12m
7vz 98
7w5 119 119 1cm 119 119 1cm
843 np
8c8 12m
8hy ty
8ia pf pf
8ik 12d
8is 12m
8sc 60
8sf ib
933 0
93s f1
wwv 0
x6n xo
xf2 gy
188w te
188y l3 l3 l3 l3 l3 l3 l3 l3 l3 l3 cx cx cx cx cx cx cx cx cx cx cx cx cx cx cx cx cx cx is j0 nr o7 nv o6 lc lj cx cx gp ih cx cx hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd hd 7a 7a 7a 7a bq 8a 91 9z ag cu co 8a 8a a5 8a 8a 8a 8a b1 b1
18bu i0 ic bj hq ij gs gs i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 ae ae ae ae cn cn rs cy dw i1 rs fn fn fn fn gs gs 8v 7h 7h 7h 7h ip ip ip ip ip ip ip ip ip ip ip ip ip ih 5z cm 7w 7w ck br ck 84 cl ck gn cc bl 7w 7w b0 7i ab aq b1 ao as 9n as as
18eg aw aq ax 6o 6o
18f0 b0 7i ab aq b1 ao as 9n as as bq
18fn 7a 6p 6n
18g6 gx
18g9 cd lx
18gc 7l h0 gx f2
18gh da dw gx
18gn gx h0
18gx gx 7l
18h0 gx
18h6 dw 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12m 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d
18ir ck
18lf fn
18lu qj 119 22i qj 119 qj 119 22i qj 119 119 1cm 119 1cm
18m9 8y k8 k8 k8 k8 k8 k8 ic ic kh k3 k3 gu gu gu gu gf ku kq kq kq 7p 7p 7p 7p jk fq fq pn pn l4 l4 ld ld ld ld ld li ld hy i5 i5 i5 i3 i3 i3 i3 id id kp kp kp kp kp kp kp km kp k8 sd sd sd k0 k0 ju ju ju i5 i5 l3 cx cx cx cx fz fz fz fz fz fz hd hd g7 hd hd gg gg gg gg at he h1 h1 h1 7a 7a 7a 7a 7a 7a 7a fu bn 7a 7a p1 p1 h0 h0 gx gx gx gx gx gv gx hd b1 b1 b1 fa fa fa fa fa 9u 9u 9u h1 h1 h1 h1 h1 h1 h1 hy h1 gb nc nc nc ft ft gd gd gd fq fq hd hd hd hd hd hd 7a 9n co 8a 8a 9a 9a 9a h0 h0 h0 h0 h0 h0 h0 i1 h0 gu 7p ks sp hp l4 ld kh ip jm p7 cx gg nj e7 h1 gx g7 gi ls jd 8a h0 h0 8a 8a h0 h0 h0 8v 8v 8v 8v 8v ql 8m f4 8v 8v hq 8v 7h 7h 7h 7h 7h 8v jn jn jn ch 0 0 0 0 0 0 h0 7l mx jn h0 80 ct ct gx gx gx gx gx gx h0 h0 da da dw dw bq 9b 7l 8v
1b0h 8v k8 ju fz gd 9a 0
1b0p 12d fe
1b0s ic 9n 9x 8r 9n nr al
1b10 ej
1b13 fu
1b19 9a 9a b4 9a 9a 9a 9a 9a 9a h0 h0 ik h0 h0 h0 h0 h0 h0 h0 h0 h0 h0 h0 h0 h0 h0 i1 i1 i1 i1 i1 i1 h0 h0 h0 h0 h0 h0 h0 h0 h0
1b2f 7h av av av av av av av av av av av av i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 i1 mx 12m 12d 12d ku jk fq l4 i5 i3 l3 fu 7a h0 b1 fa 9u 8a 9a
1b47 k6 8v 8v 8v fb fb 8n 8n 8n 0 fn 68 9t a9 aw b4 8y 8y 5v 8u 0 0 9s 9s 7j bm bm 7i 82 82 7o 82 ev 9s 6 6 cb cb 6 5 0 6 0 0 9 jm h0 9s 6 7j 2 0 9 a 7 a da 3 5 0 4l 0 6 6 6 3 5 9 80 ct ct 9i 9i dw dw dw gt 6 1 d4
1b6g 8 0 7 0 7 a cx fb 7p b2
1cqr 0
1edb 0
2q7j pf 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d 12d
2q96 hz hj
2rm8 22i
2rma 22i
`;
