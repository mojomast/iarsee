"""Deterministic pixel artwork for the Genesis release. Rebuild with Pillow."""
from pathlib import Path
from random import Random
from math import exp, sin, cos, pi
from PIL import Image, ImageDraw, ImageColor

rng = Random(1701)
rand = rng.randint
W, H = 280, 132
im = Image.new("RGB", (W, H))
pen = ImageDraw.Draw(im)
px = im.load()

def mix(a, b, p):
    return tuple(round(x + (y-x)*min(1, max(0,p))) for x,y in zip(a,b))

def rgb(hexcode):
    return ImageColor.getrgb("#"+hexcode)

def ramp(stops, y):
    for (k,a),(m,b) in zip(stops, stops[1:]):
        if y <= m:
            return mix(rgb(a),rgb(b),(y-k)/(m-k))
    return rgb(stops[-1][1])

sky = [(0,"070c23"),(31,"141c48"),(57,"353376"),(74,"7e4a9e"),(89,"ff8279"),(97,"ffce92")]
for y in range(99):
    for x in range(W):
        u = (x-141)/115
        p = ramp(sky,y-11*u*u+rand(-1,1))
        # Two overlapping ribbons of luminous interstellar dust.
        for h,c in [(74-0.32*x+7*sin(x/23),"2aa5aa"),(79-0.29*x-5*sin(x/19),"8064d2")]:
            a = exp(-((y-h)/10)**2)*(0.17+0.08*sin(x/4)+0.10*rng.random())
            p=mix(p,rgb(c),a)
        p=mix(p,rgb("ffb277"),.6*exp(-((x-147)/39)**2-((y-93)/14)**2))
        px[x,y] = tuple(min(255,(q//4)*4) for q in p)

for _ in range(288):
    x,y=rand(0,279),rand(0,79)
    px[x,y]=mix(px[x,y],rng.choice([rgb("a1f7ff"),rgb("ffd1ff")]),rng.uniform(.14,.89))
for x,y in [(28,23),(73,18),(188,28),(238,9),(209,68),(61,57),(253,59),(115,11)]:
    pen.line((x-1,y,x+1,y),"#92a4e5")
    pen.line((x,y-2,x,y+2),"#9acbdc")
    px[x,y]=(255,255,255)

# A tilted ring passes behind and then in front of the planet.
def ring(a,b,near):
    for i in range(320):
        angle=pi*(i/320+(0 if near else 1))
        x=a*cos(angle)
        y=b*sin(angle)-x*.39
        pen.point((round(232+x),round(31+y)), "#ffc0ae" if near else "#a273ae")
for s in (24,26,27):
    ring(s,s/5,False)
for y in range(-14,15):
    for x in range(-14,15):
        if x*x+y*y>196:continue
        band=y+x*.39
        p=ramp([(-16,"fff6b6"),(-6,"ffab85"),(0,"fc7998"),(8,"aa539b"),(16,"453476")],band)
        if int(band)%6==1: p=mix(p,rgb("7b377e"),.36)
        if (x+7)**2+(y+6)**2>18**2:p=mix(p,rgb("453476"),.62)
        px[232+x,31+y]=p
for s in (24,26,27):
    ring(s,s/5,True)
pen.ellipse((205,16,209,20),"#b1a0db")
pen.ellipse((205,16,207,18),"#ffe0c8")

for _ in range(105):
    x,y=rand(0,W),rand(68,92)
    c=px[min(x,W-1),y]
    pen.line((x,y,x+rand(2,31),y),mix(c,rgb("ffc18d"),rng.uniform(.08,.36)))
for y in range(78,97):
    radius=int((12**2-(y-90)**2)**.5)
    if y not in (88,92,95):
        pen.line((145-radius,y,145+radius,y),"#ffecac")

# Parallax layers, lit mountain facets and a tiny skyline across the inlet.
for k,(dark,light) in enumerate([("794886","c0699a"),("4d3776","965290"),("242450","564076")]):
    off=rand(0,200)
    for x in range(W):
        a=abs(x-142)/142
        y=int(92+3*k-a*(24-2*k+6*sin(x/10+off)+4*sin(x/4)+2*sin(x/2.5+off))+rand(-1,1))
        pen.line((x,y,x,98),"#"+dark)
        if (x<140)==(cos(x/4)>0):
            pen.line((x,y,x,y+rand(0,3)),"#"+light)
for x in range(3,280,3):
    if 117<x<166:continue
    h=rand(3,12)
    pen.rectangle((x,99-h,x+rand(2,5),99),"#151d41")
    for y in range(101-h,99,2):
        if rand(0,2):pen.point((x+1,y),rng.choice(["#bc89c4","#ffbf92","#5e69ae"]))
for y in range(99,H):
    for x in range(W):
        reflection=px[x,max(50,int(97-(y-99)*1.8))]
        px[x,y]=mix(reflection,rgb("1d2457"),.45)
    for _ in range(24):
        x=rand(0,W-1)
        pen.line((x,y,x+rand(1,14),y),mix(px[x,y],rgb("75beff"),rng.uniform(0,.23)))
    for _ in range(3):
        x=145+rand(-11,8)*(y-75)//29
        pen.line((x,y,x+rand(1,8),y),mix(px[x,y],rgb("ffca82"),rng.uniform(.16,.97)))

def pine(x,y,h):
    pen.line((x,y-h,x,y),"#080e26")
    for i in range(2,h-1):
        span=int((i*.19)*(1-(i%4)*.12))
        pen.line((x-span,y-h+i,x+span,y-h+i),"#080e26")

for x in range(W):
    y=int(103+(1-abs(x-140)/140)*42+3*sin(x/13))
    pen.line((x,y,x,H),"#080e26")
    if rand(0,3)==0:pine(x,y,rand(5,13)+int(20*abs(x-140)/140)**2//20)
for x,y,h in [(9,112,49),(17,119,40),(264,116,38),(278,112,56),(235,122,26)]:
    pine(x,y,h)

# The first broadcast, from the roof of a little observatory.
pen.polygon([(32,116),(32,103),(44,96),(55,103),(55,116)],"#080e26")
for x in (36,40,49):
    pen.rectangle((x,105,x+1,108),"#ffc57c")
for x in (49,59):
    pen.line((x,109,54,73),"#080e26")
pen.line((54,73,54,63),"#080e26")
for i in range(5):
    pen.line((53-i,75+i*6,55+i,81+i*6),"#080e26")
    pen.line((55+i,75+i*6,53-i,81+i*6),"#080e26")
pen.rectangle((53,63,55,64),"#ff7b83")
for r in (4,8,12):
    for a in (140,-40):
        pen.arc((54-r,64-r,54+r,64+r),a,a+80,"#8de9ec")

# Composite at the embedded texture's resolution to keep the bevels sharp.
im = im.resize((4*W,4*H), Image.Resampling.NEAREST)
logo = Image.open(Path(__file__).with_name("wordmark.png"))
logo.thumbnail((650,182), Image.Resampling.LANCZOS)
left = (im.width-logo.width)//2
im.paste("#140e38", (left,102,left+logo.width,102+logo.height), logo)
im.paste(logo, (left,94), logo)
im.save(Path(__file__).with_name("genesis.png"))
