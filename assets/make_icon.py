"""Build original iarsee lettering, the wide lockup and Windows icon.

Requires Pillow, NumPy and SciPy. All measurements are in design units.
"""
from pathlib import Path
from PIL import Image, ImageDraw
import numpy as np
from scipy.ndimage import distance_transform_edt, gaussian_filter

HERE = Path(__file__).resolve().parent
S = 4
BLUE = ["91bdff", "508bff", "385fe0", "2637a5"]
RED = ["ffb33b", "ff7314", "fc4009", "c91604"]
GOLD = ["fff791", "ffdb38", "ffae0e", "f47600"]


def letter(c):
    mask = Image.new("L", (115*S, 144*S))
    p = ImageDraw.Draw(mask)
    def box(x, y, w, h, r=0, fill=255):
        p.rounded_rectangle((x*S, (y+36)*S, (x+w)*S-1, (y+36+h)*S-1), r*S, fill)
    if c == "i":
        box(0,-32,43,29,4)
        box(0,1,43,97,3)
    if c == "a":
        box(0,0,103,99,49)
        box(72,1,34,97,3)
        box(34,29,38,41,19,0)
    if c == "r":
        box(0,1,37,97,3)
        box(13,0,68,98,33)
        box(37,32,55,73,21,0)
        box(61,32,39,73,0,0)
        box(50,0,31,32,3)
    if c == "s":
        box(2,0,70,60,30)
        box(34,0,43,25,3)
        box(33,25,60,12,6,0)
        box(10,37,71,62,31)
        box(27,37,28,23)
        box(0,74,49,25,3)
        box(0,60,49,14,7,0)
        box(0,60,23,14,0,0)
    if c in "e*":
        box(0,0,94,99,47)
        if c == "e":
            box(29,22,36,31,15,0)
            box(25,38,43,16)
            box(29,58,44,17,8,0)
            box(47,58,60,17,0,0)
            box(47,75,38,24,4)
        else:
            # Open the right edge of the e into a crooked grin.
            for x in range(31*S,94*S):
                d = (x/S-31)/63
                top = round(S*(93-13*d*d))
                bottom = round(S*(94+25*np.sin(min(1,d*1.26)*np.pi)+5*d))
                p.line((x,top,x,bottom),0)
    return mask


def face_details():
    art = Image.new("RGBA", (115*S,144*S))
    pen = ImageDraw.Draw(art)
    def pts(points):
        return [(round(x*S), round((y+36)*S)) for x,y in points]
    def dot(x,y,r,color):
        pen.ellipse(pts([(x-r,y-r),(x+r,y+r)]),color)
    ink = "#35132c"
    for x,y,r,ox,oy,size in [(32,30,19,5,3,8), (68,28,13,-5,-2,3.8)]:
        dot(x,y+1,r+2,"#cd5900")
        dot(x,y,r+1,ink)
        dot(x,y,r-1,"#ffced0")
        dot(x,y-1,r-2,"#fffbee")
        dot(x+ox,y+oy,size,ink)
        dot(x+ox-1,y+oy-2,size*.28,"white")
    pen.line(pts([(55,11),(63,8),(70,10)]),ink,2*S)
    pen.polygon(pts([(23,51),(32,55),(49,55),(68,52),(88,44),(81,62),
                     (71,76),(59,83),(48,82),(38,75),(31,65)]),ink)
    pen.polygon(pts([(37,69),(46,69),(53,72),(60,68),(70,69),(62,78),(54,81),(46,78)]),"#ed3e58")
    pen.polygon(pts([(31,57),(49,57),(68,54),(84,48),(74,65),(71,56),
                     (63,65),(60,57),(54,68),(49,59),(43,66),(40,59),(37,63)]),"#fff9dc")
    pen.polygon(pts([(47,78),(50,73),(54,80),(60,72),(63,76),(58,80),(53,81)]),"#fff5cd")
    return art


def shade(mask, palette):
    face = np.array(mask)>0
    dist = distance_transform_edt(face) / S
    y, x = np.indices(face.shape)/S
    # Carve a shallow bevel with light coming from the top left.
    dy, dx = np.gradient(gaussian_filter(np.minimum(dist, 3), S*.32)*S)
    light = (dx*.55 + dy*.84) * 69 + np.exp(-((dist-1.3)**2))*21
    stops = np.array([list(bytes.fromhex(color)) for color in palette])
    color = np.stack([np.interp(y,[35,56,98,135], channel) for channel in stops.T], axis=2)
    if palette == GOLD:
        color += np.exp(-((x-30)**2+(y-63)**2)/390)[:,:,None]*[10,40,77]
    def image(values):
        return Image.fromarray(np.dstack([values.clip(0,255),face*255]).astype("uint8"))
    return image(color+light[:,:,None]), image(color*.63 + (dx*12)[:,:,None])


def render(stacked):
    groups = [("iar", [0,47,157], BLUE), ("see",[0,85,182],RED)]
    out = Image.new("RGBA", ((294 if stacked else 539)*S, (252 if stacked else 151)*S))
    for row,(word,offsets,palette) in enumerate(groups):
        x = (24 if row == 0 else 5) if stacked else (5 if row == 0 else 249)
        y = 0 if not row or not stacked else 100
        for i,(c,left) in enumerate(zip(word,offsets)):
            smile = row == 1 and i == 2
            front, side = shade(letter("*" if smile else c), GOLD if smile else palette)
            for depth in range(10*S,0,-1):
                out.alpha_composite(side, ((x+left)*S + depth*4//5,y*S+depth))
            out.alpha_composite(front, ((x+left)*S, y*S))
            if smile:
                out.alpha_composite(face_details(), ((x+left)*S, y*S))
    return out.crop(out.getbbox())


if __name__ == "__main__":
    logo = render(True)
    logo.save(HERE / "iarsee.png")
    render(False).save(HERE / "wordmark.png")
    icon = Image.new("RGBA", (logo.width,logo.width))
    icon.alpha_composite(logo, (0,(logo.width-logo.height)//2))
    icon.save(HERE / "iarsee.ico", sizes=[(n, n) for n in (16, 20, 24, 32, 40, 48, 64, 128, 256)])
