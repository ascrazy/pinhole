"""Draws the photo of the example: the door of a café that does not exist, in Greenwich, on the prime meridian.

The café, its number (from the range that is kept free for films) and everything else on the door are made up. What the
door says is in door.json as well, so change both together. This prints where each of them is on the photo.

Needs Pillow and Firefox, and these fonts beside it, which are not in the repository (all under the SIL Open Font
License), from https://cdn.jsdelivr.net/npm/@fontsource/<font>@5.0.0/files/:
playfair-display-latin-600-normal.woff2, playfair-display-latin-700-italic.woff2,
josefin-sans-latin-600-normal.woff2 and caveat-latin-600-normal.woff2
"""
import math,random,subprocess,tempfile,pathlib,shutil,sys
from PIL import Image
R=random.Random(7); W,H=1600,1200; F=1230
HERE=pathlib.Path(__file__).parent
YAW=math.radians(28); PITCH=math.radians(-1.5); CAM=(-.25,1.5,1.7)
def proj(X,Y,Z):
    x,y,z=X-CAM[0],Y-CAM[1],CAM[2]-Z
    a=x*math.cos(YAW)-z*math.sin(YAW); d=x*math.sin(YAW)+z*math.cos(YAW)
    b=y*math.cos(PITCH)-d*math.sin(PITCH); d=d*math.cos(PITCH)+y*math.sin(PITCH)
    return W/2+F*a/d, H/2-F*b/d
def solve(A,b):
    n=len(b);M=[r[:]+[v] for r,v in zip(A,b)]
    for i in range(n):
        p=max(range(i,n),key=lambda r:abs(M[r][i]));M[i],M[p]=M[p],M[i]
        for r in range(n):
            if r!=i:
                k=M[r][i]/M[i][i];M[r]=[u-k*v for u,v in zip(M[r],M[i])]
    return [M[i][n]/M[i][i] for i in range(n)]
def mat(w,h,pts):
    A=[];b=[]
    for (x,y),(u,v) in zip([(0,0),(w,0),(w,h),(0,h)],pts):
        A+=[[x,y,1,0,0,0,-x*u,-y*u],[0,0,0,x,y,1,-x*v,-y*v]];b+=[u,v]
    a,b_,c,d,e,f,g,h_=solve(A,b)
    return 'matrix3d(%s)'%','.join('%.10f'%v for v in(a,d,0,g,b_,e,0,h_,0,0,1,0,c,f,0,1))
def leaf(x,y,l,a,c,w=.34):
    return f'<path transform="translate({x:.0f} {y:.0f}) rotate({a:.0f})" d="M0 0Q{l*.5:.1f} {-l*w:.1f} {l:.1f} 0Q{l*.5:.1f} {l*w:.1f} 0 0Z" fill="{c}"/>'
def blobs(x0,x1,y,h,n,cols,r0,r1):
    o=''
    for i in range(n):
        x=R.uniform(x0,x1);yy=y-h*R.random()**1.2
        o+=f'<circle cx="{x:.0f}" cy="{yy:.0f}" r="{R.uniform(r0,r1):.0f}" fill="{R.choice(cols)}"/>'
    return o
# ---- background
def tree(x,y,s):
    o=f'<path d="M{x-4*s} {y}L{x-2*s} {y-60*s}H{x+2*s}L{x+4*s} {y}Z" fill="#5a4a38"/>'
    for lay,cols in enumerate((['#3f6437','#476d3b'],['#567f43','#5f8a49'],['#7ba458','#86ad60'])):
        for i in range(34):
            a=R.uniform(0,6.28);q=R.random()**.5*(44-lay*9)*s
            o+=f'<circle cx="{x+math.cos(a)*q-lay*5*s:.1f}" cy="{y-82*s+math.sin(a)*q*.85-lay*8*s:.1f}" r="{R.uniform(6,13-lay*2)*s:.1f}" fill="{R.choice(cols)}"/>'
    return o
def observatory(x,y,s):
    o=f'<g transform="translate({x} {y}) scale({s})">'
    brick='url(#ob)';stone='#e8dcc2'
    # low wings, then the tall octagon room
    o+=f'<rect x="-60" y="-62" width="70" height="62" fill="{brick}"/><rect x="-64" y="-67" width="76" height="6" fill="{stone}"/>'
    o+=f'<rect x="170" y="-70" width="86" height="70" fill="{brick}"/><rect x="167" y="-75" width="92" height="6" fill="{stone}"/>'
    for xx in(-46,-20,184,208,232): o+=f'<rect x="{xx-3}" y="-49" width="19" height="31" fill="{stone}"/><rect x="{xx}" y="-46" width="13" height="26" fill="#43525c"/><path d="M{xx+6.5} -46v26M{xx} -33h13" stroke="#f3ecdb" stroke-width="1.5"/>'
    o+=f'<rect x="10" y="-132" width="160" height="132" fill="{brick}"/><path d="M122 -132h48V0h-48z" fill="#000" opacity=".13"/>'
    for xx in(10,58,116,164): 
        for k in range(11): o+=f'<rect x="{xx-3-(k%2)*1.5}" y="{-131+k*12}" width="{9+(k%2)*3}" height="11" fill="{stone}"/>'
    o+=f'<rect x="4" y="-140" width="172" height="8" fill="{stone}"/><rect x="6" y="-157" width="168" height="4" fill="{stone}"/>'
    for k in range(27): o+=f'<rect x="{9+k*6.1:.1f}" y="-153" width="2.6" height="13" fill="{stone}"/>'
    for xx in(25,76,130):
        o+=f'<rect x="{xx-4}" y="-122" width="30" height="76" fill="{stone}"/><rect x="{xx}" y="-118" width="22" height="69" fill="#3e4f5b"/><path d="M{xx} -118h22l-22 40z" fill="#9db8c6" opacity=".5"/><path d="M{xx+11} -118v69M{xx} -101h22M{xx} -84h22M{xx} -67h22" stroke="#f3ecdb" stroke-width="1.8"/>'
        o+=f'<rect x="{xx}" y="-34" width="22" height="24" fill="#3e4f5b" stroke="{stone}" stroke-width="3"/>'
    for xx in(4,146):
        o+=f'<rect x="{xx}" y="-182" width="30" height="44" fill="{brick}"/><rect x="{xx-3}" y="-186" width="36" height="6" fill="{stone}"/><rect x="{xx+10}" y="-174" width="10" height="24" fill="#3e4f5b" stroke="{stone}" stroke-width="2.5"/><path d="M{xx-1} -186C{xx} -202 {xx+9} -203 {xx+15} -214C{xx+21} -203 {xx+30} -202 {xx+31} -186Z" fill="#66737a"/><path d="M{xx+3} -188C{xx+5} -200 {xx+11} -202 {xx+15} -212L{xx+13} -188Z" fill="#94a3a9"/>'
    o+='<path d="M161 -212V-286M153 -272h16" stroke="#f4f1ea" stroke-width="3"/><circle cx="161" cy="-243" r="14" fill="#c8332b"/><circle cx="157" cy="-248" r="5" fill="#ee8a7c"/>'
    return o+'</g>'
def background():
    o='<rect x="-100" y="-100" width="1800" height="1400" fill="url(#sky)"/><g filter="url(#b14)" fill="#fff">'
    for x,y,r in((1230,150,40),(1290,130,58),(1360,150,46),(1420,165,30),(1540,290,34),(1590,275,44),(1180,290,30)): o+=f'<ellipse cx="{x}" cy="{y}" rx="{r*1.5}" ry="{r*.62}" opacity=".85"/>'
    o+='</g><path d="M1000 640V560C1130 480 1260 452 1420 455S1600 480 1700 500V660H1000Z" fill="url(#hill)"/>'
    o+=tree(1185,478,.9)+tree(1525,472,1.0)+tree(1590,486,1.15)+observatory(1236,462,.98)
    o+='<path d="M1000 660V570C1160 500 1300 470 1420 474S1600 496 1700 520V680H1000Z" fill="url(#lawn)"/>'
    o+='<path d="M1408 474C1380 500 1470 515 1442 545S1330 590 1372 640L1452 640C1420 592 1500 575 1494 543S1420 502 1424 474Z" fill="#d9cba9"/>'
    for i in range(420):
        x=R.uniform(1000,1700);y=R.uniform(505,636);o+=f'<path d="M{x:.0f} {y:.0f}l{R.uniform(-2,2):.0f} -{R.uniform(3,8):.0f}" stroke="{R.choice(["#6f9a4a","#a5c272","#557f3c"])}" stroke-width="1.4"/>'
    o+='<path d="M1408 474C1380 500 1470 515 1442 545S1330 590 1372 640L1452 640C1420 592 1500 575 1494 543S1420 502 1424 474Z" fill="#d9cba9" opacity=".92"/>'
    o+=tree(1215,585,1.05)+tree(1562,600,1.5)
    for x,y,s,c,d in((1424,596,1,'#b4452f','#2d3a4a'),(1441,598,.94,'#e0b24a','#3a3a40'),(1466,548,.55,'#39658a','#333')):
        o+=f'<g transform="translate({x} {y}) scale({s})"><ellipse cx="6" cy="1" rx="13" ry="2.5" opacity=".25"/><path d="M-5 0L-3 -20H4L6 0H2L0 -14L-2 0Z" fill="{d}"/><path d="M-6 -19Q-7 -38 0 -38T7 -19Z" fill="{c}"/><circle cy="-43" r="5" fill="#d9a98a"/><path d="M-5 -43a5 5 0 0 1 10 0z" fill="#4a3526"/></g>'
    # railings of the park
    o+='<path d="M1000 640H1700" stroke="#23292a" stroke-width="5"/><path d="M1000 580H1352M1474 580H1700M1000 630H1352M1474 630H1700" stroke="#23292a" stroke-width="3.5"/>'
    for x in list(range(1100,1352,11))+list(range(1480,1700,11)): o+=f'<path d="M{x} 640V572l0 -5" stroke="#23292a" stroke-width="2.6"/><circle cx="{x}" cy="569" r="2.6" fill="#23292a"/>'
    for x in(1352,1474): o+=f'<rect x="{x-7}" y="556" width="14" height="88" fill="#2b3233"/><circle cx="{x}" cy="551" r="8" fill="#2b3233"/>'
    return o
# ---- shopfront, 1000 px per metre
def timber(x,y,w,h,inset=True):
    o=f'<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="url(#paint)"/>'
    if inset: o+=f'<path d="M{x} {y+h}V{y}H{x+w}" fill="none" stroke="#5d9380" stroke-width="5"/><path d="M{x} {y+h}H{x+w}V{y}" fill="none" stroke="#0c2a22" stroke-width="5"/>'
    return o
def panel(x,y,w,h):
    return f'<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="#184439"/><path d="M{x} {y+h}V{y}H{x+w}" fill="none" stroke="#092219" stroke-width="12"/><path d="M{x} {y+h}H{x+w}V{y}" fill="none" stroke="#4f8673" stroke-width="9"/><rect x="{x+26}" y="{y+26}" width="{w-52}" height="{h-52}" fill="#22574a" stroke="#3b7362" stroke-width="4"/>'
def front():
    o='<rect width="2750" height="2900" fill="#17392f"/>'
    # brick at the end
    o+='<rect x="2410" width="340" height="2900" fill="#b9ab92"/>'
    for r in range(39):
        y=r*75;x=2410-(r%2)*112
        while x<2750:
            c=R.choice(['#a9683f','#b5744a','#9c5c3b','#c08455','#8f5238','#b06c48'])
            a=max(x,2410);b=min(x+215,2750)
            if b>a: o+=f'<rect x="{a+(5 if a>2410 else 0)}" y="{y+5}" width="{b-a-5}" height="65" rx="4" fill="{c}"/><path d="M{a+8} {y+9}H{b-10}" stroke="#fff" stroke-width="4" opacity=".16"/><path d="M{a+8} {y+67}H{b-8}" stroke="#000" stroke-width="5" opacity=".18"/>'
            for _ in range(7): o+=f'<circle cx="{R.uniform(a+10,b-5) if b-a>20 else a:.0f}" cy="{y+R.uniform(12,62):.0f}" r="{R.uniform(1.5,5):.1f}" fill="#3d2115" opacity=".25"/>'
            x+=225
    o+='<rect x="2410" width="46" height="2900" fill="url(#sh)"/>'
    # pilasters
    o+=timber(760,0,340,2900)+panel(810,560,240,1500)+panel(810,2120,240,560)
    o+=timber(2300,0,112,2900)+''.join(f'<rect x="{2322+k*25}" y="560" width="11" height="2050" rx="5" fill="#0f3228"/><rect x="{2334+k*25}" y="560" width="4" height="2050" fill="#4f8673"/>' for k in range(3))
    # light above the door
    o+=timber(1100,0,1200,2900,False)+'<rect x="1180" y="100" width="1040" height="500" fill="#20302f"/><path d="M1180 600L1500 100H1800L1480 600Z" fill="#bcd3d6" opacity=".25"/><rect x="1180" y="100" width="1040" height="500" fill="none" stroke="#0a241c" stroke-width="12"/>'
    o+='<text x="1700" y="470" text-anchor="middle" font-family="Jo" font-size="120" letter-spacing="20" fill="url(#gold)" stroke="#5a3d12" stroke-width="2">0° 0′ 0″</text>'
    o+='<rect x="1100" y="640" width="1200" height="52" fill="#2c6353"/><rect x="1100" y="692" width="1200" height="30" fill="#05140f" opacity=".55"/>'
    # the door itself, a little behind its frame
    o+='<rect x="1160" y="700" width="1080" height="2200" fill="#071a14"/>'+timber(1174,712,1052,2190)
    o+='<rect x="1160" y="700" width="1080" height="46" fill="#000" opacity=".3" filter="url(#b14)"/>'
    o+=panel(1290,2280,820,470)
    o+='<rect x="1268" y="768" width="864" height="1414" fill="#0b2a21"/><path d="M1268 2182H2132V768" fill="none" stroke="#5d9380" stroke-width="10"/>'
    o+='<svg x="1300" y="800" width="800" height="1350" viewBox="0 0 800 1350">'+glass()+'</svg>'
    # handle, lock, letter box
    o+='<g transform="translate(2178 1640)"><rect x="-25" y="-150" width="54" height="330" rx="12" fill="#000" opacity=".35"/><rect x="-28" y="-160" width="54" height="330" rx="12" fill="url(#brass)" stroke="#6b4a18" stroke-width="3"/><circle cy="110" r="12" fill="#2b1d0a"/><path d="M-5 110h10l4 34h-18z" fill="#2b1d0a"/><path d="M-118 -52q60 -14 118 0v26q-60 -12 -112 2z" fill="#000" opacity=".35" transform="translate(8 20)"/><path d="M-122 -62Q-60 -78 2 -62V-34Q-60 -46 -112 -32Q-130 -42 -122 -62Z" fill="url(#brass)" stroke="#6b4a18" stroke-width="3"/><circle cy="-48" r="25" fill="url(#brass)" stroke="#6b4a18" stroke-width="3"/></g>'
    # brass plaque and lantern on the brick
    o+='<g transform="translate(2580 1230)"><rect x="-108" y="-72" width="224" height="160" rx="8" fill="#000" opacity=".35"/><rect x="-112" y="-80" width="224" height="160" rx="8" fill="url(#brass)" stroke="#6b4a18" stroke-width="4"/><g font-family="Jo" text-anchor="middle" fill="#3d2a0d"><text y="-22" font-size="33">PRIME</text><text y="16" font-size="33">MERIDIAN</text><text y="56" font-size="28">Longitude 0°</text></g></g>'
    o+='<g transform="translate(2580 760)"><path d="M-90 -40H0V0" fill="none" stroke="#15191a" stroke-width="16"/><path d="M-70 20H70L48 190H-48Z" fill="#ffe7a8" opacity=".95"/><path d="M-70 20H70L48 190H-48ZM0 20V190M-84 20L-30 -36H30L84 20Z" fill="none" stroke="#15191a" stroke-width="11"/><path d="M-84 20L-30 -36H30L84 20Z" fill="#232a2b"/><rect x="-54" y="188" width="108" height="18" fill="#15191a"/></g>'
    # dappled shade of a tree across the street
    sh=''.join(leaf(R.uniform(700,2750),R.uniform(0,1100)*R.random()+R.uniform(0,300),R.uniform(70,170),R.uniform(0,360),'#04140f') for _ in range(190))
    o+=f'<g filter="url(#b14)" opacity=".2">{sh}</g><rect width="2750" height="2900" fill="url(#light)"/>'
    return o
def glass():
    o='<rect width="800" height="1350" fill="url(#room)"/><g filter="url(#b6)">'
    # the room: shelves with cups, lamps, a counter with its machine, chairs
    for y in(470,590): 
        o+=f'<rect x="40" y="{y}" width="470" height="9" fill="#6d4a2c"/>'
        for k in range(11): o+=f'<rect x="{52+k*41}" y="{y-R.choice((24,30,46))}" width="{R.choice((18,24,28))}" height="46" rx="5" fill="{R.choice(["#c9bba0","#b5653f","#7f9aa0","#d8cfbd","#946a3e"])}" opacity=".6"/>'
        o+=f'<rect x="40" y="{y+9}" width="470" height="24" fill="#1a1713"/>'
    o+='<rect x="0" y="960" width="560" height="390" fill="#4b3220"/><rect x="0" y="940" width="580" height="26" fill="#9a7146"/><rect x="330" y="820" width="190" height="122" rx="10" fill="#99a3a4"/><rect x="346" y="860" width="158" height="44" fill="#2b2f30"/><path d="M40 942l10 -70h100l10 70z" fill="#d9a65a" opacity=".7"/>'
    o+='<path d="M610 1350V1010H760V1350M610 1150H760" stroke="#8a6238" stroke-width="18" fill="none"/></g>'
    for x,y in((140,250),(400,200),(660,265)):
        o+=f'<path d="M{x} 0V{y-50}" stroke="#0a0a08" stroke-width="5"/><circle cx="{x}" cy="{y+20}" r="120" fill="url(#glow)"/><g filter="url(#b3)"><path d="M{x-52} {y}q8 -52 52 -54q44 2 52 54z" fill="#1e1a14"/><ellipse cx="{x}" cy="{y+3}" rx="44" ry="11" fill="#ffe9b0"/></g>'
    # darker behind the letters, as at a real door with its light off
    o+='<rect width="800" height="1350" fill="#0d1f1b" opacity=".58"/>'
    # what the glass mirrors: sky, trees, whoever takes the photo
    o+='<g filter="url(#b14)"><path d="M430 0H800V620L690 560L620 330L520 250Z" fill="#b9d3dd" opacity=".22"/>'+''.join(f'<circle cx="{R.uniform(380,800):.0f}" cy="{R.uniform(330,640):.0f}" r="{R.uniform(20,60):.0f}" fill="#54785a" opacity=".14"/>' for _ in range(34))
    o+='<path d="M90 1350C80 1130 130 1060 205 1035C175 975 190 890 250 888S325 975 295 1035C370 1060 420 1130 410 1350Z" fill="#06100e" opacity=".34"/></g>'
    o+='<path d="M-40 1350L470 0H560L50 1350ZM100 1350L610 0H640L130 1350Z" fill="#fff" opacity=".055"/>'
    # gilded letters
    def gilt(body): return f'<g transform="translate(4 5)" fill="#000" stroke="#000" opacity=".5">{body}</g><g fill="url(#gold)" stroke="none">{body}</g>'
    t=lambda y,s,w,f='Pf',ls=0:f'<text x="400" y="{y}" font-family="{f}" font-size="{s}" letter-spacing="{ls}" text-anchor="middle">{w}</text>'
    line=lambda y,w:f'<rect x="{400-w/2}" y="{y}" width="{w}" height="4"/><path d="M{400} {y-9}l11 11l-11 11l-11 -11z"/>'
    globe='<g transform="translate(400 112) scale(.82)" fill="none" stroke="#e9c987" stroke-width="5"><circle r="78"/><ellipse rx="36" ry="78"/><path d="M-78 0H78M-67 -40H67M-67 40H67"/><path d="M0 -104V104" stroke="#e9563b" stroke-width="8"/></g>'
    o+=globe
    o+=gilt('<text x="400" y="368" font-family="Pi" font-size="166" text-anchor="middle">Meridian</text>')
    o+=gilt(f'<text x="412" y="448" font-family="Jo" font-size="58" letter-spacing="26" text-anchor="middle">CAFÉ</text><rect x="130" y="426" width="140" height="4"/><rect x="530" y="426" width="140" height="4"/>')
    cream=lambda b:f'<g transform="translate(3 4)" fill="#000" opacity=".5">{b}</g><g fill="#fbf4e0">{b}</g>'
    o+=cream(t(560,46,'OPENING HOURS','Jo',8))
    rows=''
    for y,a,b in((645,'Mon – Fri','7:30 – 18:00'),(727,'Sat – Sun','9:00 – 17:00')): rows+=f'<text x="70" y="{y}" font-family="Pf" font-size="58">{a}</text><text x="730" y="{y}" font-family="Pf" font-size="58" text-anchor="end">{b}</text>'
    o+=cream(rows)+gilt(line(778,520))+cream(t(868,68,'020 7946 0142'))
    # stickers
    o+='<g transform="translate(195 1085) rotate(-4)"><circle r="112" fill="#000" opacity=".3" cx="5" cy="7"/><circle r="112" fill="#fbfaf5"/><circle r="101" fill="#22678f"/><g fill="none" stroke="#fff" stroke-width="13" stroke-linecap="round"><path d="M-54 -28Q0 -76 54 -28M-34 -4Q0 -34 34 -4"/></g><circle cy="18" r="10" fill="#fff"/><text y="60" font-family="Jo" font-size="29" fill="#fff" text-anchor="middle">FREE WIFI</text><path d="M-96 -56A112 112 0 0 1 20 -110L-30 -60Z" fill="#fff" opacity=".18"/></g>'
    paw='<g fill="#7a4a24"><ellipse cy="-18" rx="27" ry="22"/><ellipse cx="-36" cy="-44" rx="11" ry="15" transform="rotate(-25 -36 -44)"/><ellipse cx="-13" cy="-62" rx="11" ry="16"/><ellipse cx="13" cy="-62" rx="11" ry="16"/><ellipse cx="36" cy="-44" rx="11" ry="15" transform="rotate(25 36 -44)"/></g>'
    o+=f'<g transform="translate(190 1262) rotate(3)"><rect x="-127" y="-48" width="264" height="108" rx="12" fill="#000" opacity=".3"/><rect x="-132" y="-54" width="264" height="108" rx="12" fill="#f6dfae"/><rect x="-124" y="-46" width="248" height="92" rx="8" fill="none" stroke="#7a4a24" stroke-width="3"/><g transform="translate(-82 24) scale(.72)">{paw}</g><text x="40" y="-5" font-family="Jo" font-size="27" fill="#5c3517" text-anchor="middle">DOGS</text><text x="40" y="27" font-family="Jo" font-size="27" fill="#5c3517" text-anchor="middle">WELCOME</text></g>'
    # the note
    o+='<g transform="translate(565 1120) rotate(4)"><path d="M-175 -150H182V168H-168Z" fill="#000" opacity=".38" filter="url(#b6)"/><path d="M-180 -160H178L176 120L140 158H-178Z" fill="url(#paper)"/><path d="M176 120L140 158L144 124Z" fill="#cfc6ae"/>'
    for k in range(5): o+=f'<path d="M-178 {-92+k*52}H176" stroke="#8fb0c9" stroke-width="2" opacity=".55"/>'
    o+='<g font-family="Cv" fill="#23324f" text-anchor="middle"><text y="-98" font-size="62">Closed</text><text y="-40" font-size="54">24–26 December</text><text y="36" font-size="48">Merry Christmas</text><text y="88" font-size="48">to you all!</text></g><path d="M-166 -24Q0 -34 164 -26" stroke="#b8402f" stroke-width="5" fill="none"/><path d="M40 122c-12 -18 -34 -2 0 24c34 -26 12 -42 0 -24z" fill="#b8402f"/>'
    o+='<g fill="#f2e7b8" opacity=".75"><path transform="translate(-172 -150) rotate(-42)" d="M-52 -17H52V17H-52Z"/><path transform="translate(170 -152) rotate(40)" d="M-52 -17H52V17H-52Z"/></g></g>'
    o+='<path d="M0 1350V0H800" fill="none" stroke="#000" stroke-width="26" opacity=".35"/><path d="M700 0H800V230Z" fill="#fff" opacity=".07"/>'
    return o
def bay():
    o='<ellipse cx="250" cy="330" rx="150" ry="140" fill="#1d3a22"/>'
    for cols,n in((['#24482a','#2c5531'],230),(['#3a6a3a','#457a42'],230),(['#6c9c55','#82ae63'],110)):
        for _ in range(n):
            a=R.uniform(0,6.28);q=R.random()**.5*185;o+=leaf(250+math.cos(a)*q,320+math.sin(a)*q*.92,R.uniform(34,62),R.uniform(0,360),R.choice(cols),.24)
    return o
DEFS='''<defs><linearGradient id="sky" x2="0" y2="1" ><stop offset=".05" stop-color="#7fb2da"/><stop offset=".5" stop-color="#e2eef3"/></linearGradient><linearGradient id="hill" x2="0" y2="1"><stop stop-color="#86ab58"/><stop offset="1" stop-color="#6f964a"/></linearGradient><linearGradient id="lawn" x2="0" y2="1"><stop stop-color="#98ba66"/><stop offset="1" stop-color="#739c4b"/></linearGradient>
<linearGradient id="paint" x2="1" y2="1"><stop stop-color="#2b6554"/><stop offset=".5" stop-color="#235547"/><stop offset="1" stop-color="#1d4a3d"/></linearGradient><linearGradient id="gold" x2=".25" y2="1"><stop stop-color="#fff0c0"/><stop offset=".45" stop-color="#e2b961"/><stop offset=".6" stop-color="#c8963c"/><stop offset="1" stop-color="#f3d58d"/></linearGradient><linearGradient id="brass" x2="1" y2="1"><stop stop-color="#f6dc96"/><stop offset=".5" stop-color="#c3923f"/><stop offset="1" stop-color="#e6c170"/></linearGradient>
<linearGradient id="paper" x2="1" y2="1"><stop stop-color="#fffdf3"/><stop offset="1" stop-color="#ece4cd"/></linearGradient><linearGradient id="room" x2="0" y2="1"><stop stop-color="#3b3226"/><stop offset=".6" stop-color="#4a3a28"/><stop offset="1" stop-color="#231c15"/></linearGradient><radialGradient id="glow"><stop stop-color="#ffd27a" stop-opacity=".75"/><stop offset="1" stop-color="#ffb84a" stop-opacity="0"/></radialGradient><linearGradient id="sh"><stop stop-opacity=".5"/><stop offset="1" stop-opacity="0"/></linearGradient><linearGradient id="light" x2="1" y2=".3"><stop offset=".25" stop-opacity=".16"/><stop offset=".6" stop-color="#fff3d0" stop-opacity=".02"/><stop offset="1" stop-color="#fff3d0" stop-opacity=".16"/></linearGradient>
<pattern id="ob" width="12" height="8" patternUnits="userSpaceOnUse"><rect width="12" height="8" fill="#9c553d"/><path d="M0 0H12M0 4H12M3 0V4M9 4V8" stroke="#bd8467" stroke-width=".8"/></pattern>
<filter id="b3"><feGaussianBlur stdDeviation="2.5"/></filter><filter id="b6" x="-20%" y="-20%" width="140%" height="140%"><feGaussianBlur stdDeviation="6"/></filter><filter id="b14" x="-20%" y="-20%" width="140%" height="140%"><feGaussianBlur stdDeviation="13"/></filter></defs>'''
def svg(w,h,body,style=''): return f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" style="position:absolute;left:0;top:0;transform-origin:0 0;{style}">{body}</svg>'
def main():
    fm=mat(2750,2900,[proj(-1.3,2.9,0),proj(1.45,2.9,0),proj(1.45,0,0),proj(-1.3,0,0)])
    g=lambda x,z:proj(x,0,z)
    # flagstones as polygons: a plane that runs behind the camera cannot be one matrix
    fl='<clipPath id="far"><path d="M1000 642H1750V1350H1000Z"/></clipPath><g clip-path="url(#far)"><path d="M1000 640H1750V1350H1000Z" fill="#a19b90"/>'
    z=.6
    while z>-60:
        d=R.choice((.45,.55,.65));x=1.45-R.random()*.6
        while x<60:
            w=R.choice((.6,.75,.9));e=.012;q=[g(x+e,z-e),g(x+w-e,z-e),g(x+w-e,z-d+e),g(x+e,z-d+e)]
            if all(900<a<2400 and 600<b<2400 for a,b in q):
                k=R.randint(-11,9);fl+='<path d="M'+'L'.join(f'{a:.1f} {b:.1f}' for a,b in q)+f'Z" fill="rgb({199+k},{191+k},{176+k})"/>'
            x+=w
        z-=d
    fl+='</g>'
    brass='<path d="M1290 1300L1408 640H1414L1340 1300Z" fill="#6b4a18"/><path d="M1295 1300L1409 640H1413L1334 1300Z" fill="url(#brass)"/>'
    shade='<path d="M1000 640H1210L1330 1300H1000Z" fill="#1b2430" opacity=".33" filter="url(#b14)"/>'
    fonts=''.join(f"@font-face{{font-family:{n};src:url({f}.woff2)}}" for n,f in(('Pf','playfair-display-latin-600-normal'),('Pi','playfair-display-latin-700-italic'),('Jo','josefin-sans-latin-600-normal'),('Cv','caveat-latin-600-normal')))
    page=f'''<!doctype html><meta charset="utf-8"><style>{fonts}text{{font-variant-numeric:lining-nums}}html,body{{margin:0;overflow:hidden;background:#889}}.z{{position:absolute;width:{W}px;height:{H}px;transform:rotate(-2.2deg) scale(1.075)}}</style><div style="position:relative;width:{W}px;height:{H}px;overflow:hidden">{svg(0,0,DEFS)}<div class="z"><div style="filter:blur(1.1px)">{svg(W,H,background(),'overflow:visible')}</div>{svg(W,H,fl+brass+shade,'overflow:visible')}{svg(2750,2900,front(),'transform:'+fm)}{svg(500,600,bay(),'overflow:visible;transform:translate(985px,905px) scale(.85);filter:blur(.6px) drop-shadow(-10px 8px 12px #0007)')}</div><div style="position:absolute;inset:0;background:radial-gradient(ellipse at 52% 48%,transparent 55%,#0a141a55)"></div></div>'''
    d=pathlib.Path(tempfile.mkdtemp(prefix='pin',dir=next(d for d in(pathlib.Path.home()/'snap/firefox/common',pathlib.Path.home()) if d.exists())))
    try:
        (d/'i.html').write_text(page);[shutil.copy(f,d) for f in HERE.glob('*.woff2')];(d/'p').mkdir()
        (d/'p/user.js').write_text('user_pref("layout.css.devPixelsPerPx","2.0");')
        subprocess.run(['firefox','--headless','--no-remote','--profile',d/'p',f'--window-size={W},{H}','--screenshot',d/'o.png',f'file://{d}/i.html'],timeout=150,capture_output=True)
        im=Image.open(d/'o.png').convert('RGB');print(im.size)
        im=im.resize((W,H),Image.LANCZOS)
        # The app puts in when the example was added. See example.rs.
        x=Image.Exif();x[0x8769]={0x9003:'2000:01:01 00:00:00'}
        deg=lambda v:(int(v),int(v%1*60),round(v*60%1*60,2))
        x[0x8825]={1:'N',2:deg(51.48168),3:'W',4:deg(.0014)}
        im.save(HERE/'door.jpg',quality=86,exif=x)
        im.crop((200,0,1400,1200)).resize((168,168),Image.LANCZOS).save(HERE/'small.jpg',quality=86)
    finally: shutil.rmtree(d)
def area(x,y,w,h):
    """A part of the glass, in its own units, as a part of the photo."""
    t=math.radians(-2.2);q=[]
    for a,b in((x,y),(x+w,y),(x,y+h),(x+w,y+h)):
        u,v=proj(a/1000,2.1-b/1000,0);u,v=(u-W/2)*1.075,(v-H/2)*1.075
        q.append(((u*math.cos(t)-v*math.sin(t)+W/2)/W,(u*math.sin(t)+v*math.cos(t)+H/2)/H))
    x0,y0=(min(p[n] for p in q) for n in(0,1));x1,y1=(max(p[n] for p in q) for n in(0,1))
    return {k:round(v,3) for k,v in zip('xywh',(x0,y0,x1-x0,y1-y0))}
for name,part in {'name':(40,215,720,245),'hours':(60,515,690,230),'phone':(170,800,460,90),'wifi':(75,965,240,240),'dogs':(50,1200,280,125),'notice':(365,945,415,350)}.items(): print(name,area(*part))
main()
