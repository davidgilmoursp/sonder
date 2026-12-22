# Cuts Sonder's static Archivo files from the variable font (google/fonts, ofl/archivo). Needs fonttools and Archivo.ttf beside it.
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont as inst
from fontTools.subset import Subsetter, Options
import os
# family, style name, wdth, wght, OS/2 class
J=[('Archivo Y2K','Medium',100,500),('Archivo Y2K','SemiBold',100,620),('Archivo Y2K','Bold',100,720),
   ('Archivo Y2K Wide','Bold',118,770),('Archivo Y2K Narrow','SemiBold',72,650)]
W={'Medium':500,'SemiBold':600,'Bold':700}
for fam,sty,wd,wg in J:
    f=inst(TTFont('Archivo.ttf'),{'wdth':wd,'wght':wg})
    n=f['name']; n.names=[r for r in n.names if r.nameID not in(1,2,3,4,6,16,17,21,22,25)]
    ps=fam.replace(' ','')+'-'+sty
    for i,s in {1:fam+' '+sty,2:'Regular',3:ps,4:fam+' '+sty,6:ps,16:fam,17:sty}.items(): n.setName(s,i,3,1,0x409); n.setName(s,i,1,0,0)
    f['OS/2'].usWeightClass=W[sty]; f['OS/2'].usWidthClass=5; f['OS/2'].fsSelection=0x40|(f['OS/2'].fsSelection&0x80); f['head'].macStyle=0
    if 'STAT' in f: del f['STAT']
    o=Options(); o.layout_features=['kern','liga','tnum','mark','mkmk','ccmp','locl','calt']; o.name_IDs=['*']; o.hinting=False
    s=Subsetter(o); s.populate(unicodes=[c for c in f.getBestCmap()]); s.subset(f)
    p=f'{ps}.ttf'; f.save(p); print(p,os.path.getsize(p)//1024,'KB',len(f.getBestCmap()))
