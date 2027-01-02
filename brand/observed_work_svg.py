#!/usr/bin/env python3
"""Static fallbacks from the same frozen anonymous writer and local outcome receipt."""
from pathlib import Path
import collections
import json
import math
from observed_work import SOURCE, FAMILIES, pack

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / 'site/images'
T = 41577


def draw(width, height, down, dark):
    pack()  # Require the pinned, validated receipt before drawing.
    jobs = json.loads(SOURCE.read_bytes())['jobs']
    ink, paper, soft, line, dye, behind = ('#f2f4fa','#17191e','#a6acc4','#30343f','#a2afff','#5a68dd') if dark else ('#171a3d','#fff','#575c7c','#dfe2f2','#3f4bd1','#a2afff')
    x0,y0,x1,y1 = (36,100,width-12,height-24) if down else (144,30,width-20,height-34)
    cross=width if down else height
    begin=38 if down else 48
    land=cross-(17 if down else 30)
    passed=land-(10 if down else 12)
    groups=[]
    for lane in FAMILIES:
        rows=sorted([(a['start_s'],a['end_s'],a['outcome'],j['local_passed_s']) for j in jobs for a in j['calls'] if a['family']==lane])
        tracks=[];assigned=[]
        for a,b,out,p in rows:
            k=next((i for i,e in enumerate(tracks) if e<=a),len(tracks))
            if k==len(tracks):tracks.append(b)
            else:tracks[k]=b
            assigned.append((a,b,out,p,k))
        groups.append((lane,assigned,len(tracks),max(4,len(tracks)+1)))
    pitch=(passed-begin-9)/sum(g[3] for g in groups)
    thick=min(9 if down else 13,pitch*.82)
    def pos(t,q): return (q,y0+(y1-y0)*t/T) if down else (x0+(x1-x0)*t/T,q)
    def f(v): return f'{v:.1f}'
    def xy(point):return ' '.join(map(f,point))
    def path(a,b):return 'M'+xy(a)+'L'+xy(b)
    def curve(a,b):
        x,y=a;u,v=b;m=max(0,(v-y if down else u-x)*.45)
        return 'M'+xy(a)+'C'+xy((x,y+m)if down else(x+m,y))+' '+xy((u,v-m)if down else(u-m,v))+' '+xy(b)
    def text(x,y,msg,size=11,align='start',tone=soft):return f'<text x="{f(x)}" y="{f(y)}" fill="{tone}" font-size="{size}" text-anchor="{align}">{msg}</text>'
    parts=[f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}" font-family="Arial,sans-serif"><rect width="{width}" height="{height}" fill="{paper}"/>']
    parts.append(text(14,20,'Observed Spool work',15,tone=ink))
    edge=begin;bars=[]
    for lane,assigned,n,size in groups:
        q=edge+size*pitch/2;edge+=size*pitch
        parts.append(text(q,56,'Unknown' if lane=='Unidentified' else lane,8,'middle',ink) if down else text(10,q+4,lane,12,tone=ink))
        for k in range(n):
            rail=q+(k-(n-1)/2)*pitch
            parts.append(f'<path d="{path(pos(0,rail),pos(T,rail))}" stroke="{line}" stroke-opacity=".48" fill="none"/>')
        threads=[]
        for a,b,out,p,k in assigned:
            q2=q+(k-(n-1)/2)*pitch
            start,end=pos(a,q2),pos(b,q2)
            threads.append(curve(end,pos(p,passed)))
            length=(end[1]-start[1]) if down else (end[0]-start[0])
            x,y,w,h=(start[0]-thick/2,start[1],thick,length) if down else (start[0],start[1]-thick/2,length,thick)
            bars.append(f'<rect x="{f(x)}" y="{f(y)}" width="{f(w)}" height="{f(h)}" rx="{f(min(thick,length)/2)}" fill="{dye if out=="replied" else paper}" stroke="{dye if out=="replied" else ink if out=="stopped" else behind}"/>')
        parts.append(f'<path d="{"".join(threads)}" stroke="{behind}" stroke-opacity=".83" stroke-width="1.2" fill="none"/>')
    parts.append(f'<path d="{path(pos(0,land),pos(T,land))}" stroke="{behind}" stroke-width="1.5" fill="none"/>')
    parts.append(text(land-3,77,'Landed',8,'middle',ink) if down else text(10,land+4,'Local land',12,tone=ink))
    parts.append(f'<path d="{"".join(curve(pos(j["local_passed_s"],passed),pos(j["local_landed_s"],land))for j in jobs)}" stroke="{behind}" stroke-opacity=".7" stroke-width="1.2" fill="none"/>')
    parts.extend(bars)
    for key,q,tone in [('local_passed_s',passed,'#52b79c'),('local_landed_s',land,ink)]:
        for t,n in collections.Counter(j[key] for j in jobs).items():
            x,y=pos(t,q);parts.append(f'<circle cx="{f(x)}" cy="{f(y)}" r="{f(min(5,1.4+math.sqrt(n)*.7))}" fill="{tone}"/>')
    for t in range(50400,91547,3600 if down else 7200):
        sec=t-49969;x,y=pos(sec,begin);m=t//60%1440;clock=f'{m//60%12 or 12}:{m%60:02} '+('AM' if m<720 else 'PM')
        parts.append(text(3,y,clock,8) if down else text(x,height-4,clock,10,'middle'))
    parts.append('</svg>\n')
    return ''.join(parts)


if __name__=='__main__':
    for name,w,h,down,dark in [('observed',900,670,False,False),('observed-dark',900,670,False,True),('observed-long',390,2150,True,True)]:
        (OUT/(name+'.svg')).write_text(draw(w,h,down,dark))
