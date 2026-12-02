import json,glob,os,sys
R=sys.argv[2] if len(sys.argv) > 2 else os.path.join(os.environ.get('USERPROFILE', '.'), 'Videos', 'Finals Replay', 'sessions') + os.sep
N=sys.argv[1]
for f in sorted(glob.glob(N+'/*.json')):
    b=os.path.basename(f)
    try: o=json.load(open(R+b,encoding='utf-8')); n=json.load(open(f,encoding='utf-8'))
    except Exception: continue
    if 'matches' not in o: continue
    diffs=[]
    for k in ('elims','deaths','assists','revives'):
        if o['totals'].get(k)!=n['totals'].get(k): diffs.append(f"{k} {o['totals'].get(k)}->{n['totals'].get(k)}")
    for mo,mn in zip(o['matches'],n['matches']):
        on={p['name'] for p in mo['lobby']['players']}; nn={p['name'] for p in mn['lobby']['players']}
        if on!=nn: diffs.append(f"{mo['label']}: -{sorted(on-nn)} +{sorted(nn-on)}")
        eo=[(e['kind'],e['detail'],e['status']) for e in mo['events'] if e['kind'] in('elim','death')]
        en=[(e['kind'],e['detail'],e['status']) for e in mn['events'] if e['kind'] in('elim','death')]
        if eo!=en:
            from collections import Counter
            co,cn=Counter(eo),Counter(en)
            diffs.append(f"{mo['label']} events: -{sorted((co-cn).elements(),key=str)} +{sorted((cn-co).elements(),key=str)}")
    ro,rn=o.get('ranked'),n.get('ranked')
    if ro and rn:
        for k in ('rs_start','total','rs_after','perf_bonus','check','note'):
            if ro.get(k)!=rn.get(k): diffs.append(f"rs {k} {ro.get(k)}->{rn.get(k)}")
    if diffs: print(b, *diffs, sep='\n   ')
