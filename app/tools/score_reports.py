"""Score reports against what the game itself said.

usage: python score.py <dir-with-session-jsons> [glob]

- Events: per match, own elims/deaths that are real (confirmed/unverified,
  not inferred) vs the last scoreboard read. Inferred = missed; surplus
  disputed are not counted as errors (they were caught).
- Names: each lobby player whose display name (upper) equals a board read of
  that row (RS and [TAG] stripped). Players never on a board are unscored.
  Board names no lobby player carries = missing players.
- RS: ranked check == agree.
"""
import json, glob, os, re, sys
from collections import Counter
from difflib import SequenceMatcher

d = sys.argv[1]
pat = sys.argv[2] if len(sys.argv) > 2 else '2026-12-01*.json'
tot = Counter()
fails = []

def clean_board(n):
    n = re.sub(r'^\W*\d{2}[,.]?\d{3}\s+', '', n)
    n = re.sub(r'^[A-Z]{3,6}\s+(?=\S{3,})', '', n) if ' ' in n.strip() else n
    n = re.sub(r'^[\[\(\{].*?[\]\)\}]\s*', '', n)
    return n.strip()

def sim(a, b):
    return SequenceMatcher(None, a, b).ratio()

for f in sorted(glob.glob(os.path.join(d, pat))):
    s = json.load(open(f, encoding='utf-8'))
    sid = os.path.basename(f)[:-5]
    for m in s['matches']:
        tag = f"{sid} {s.get('map')} {m['label']}"
        boards = [b for b in m.get('scoreboards', []) if not b.get('rejected')]
        last = boards[-1]['row'] if boards else None
        ev = m['events']
        for kind, key in (('elim', 'elims'), ('death', 'deaths')):
            real = [e for e in ev if e['kind'] == kind and e['status'] in ('confirmed', 'unverified')]
            inf = [e for e in ev if e['kind'] == kind and e['status'] == 'inferred']
            pre = [e for e in inf if (e.get('detail') or '').startswith('Before the recording')]
            truth = (s.get('totals') if len(s['matches']) == 1 else m.get('stats') or {}).get(key)
            truth = m.get('stats', {}).get(key, truth)
            if truth is None:
                continue
            truth -= len(pre)
            tot[kind + '_prerec'] += len(pre)
            ok = min(len(real), truth)
            tot[kind + '_truth'] += truth
            tot[kind + '_ok'] += ok
            if len(real) != truth:
                fails.append(f"{tag}: {kind}s found {len(real)} of {truth} (inferred {len(inf)})")
        # Who: an elim's victim / a death's killer is an enemy in the lobby.
        team_of = {p['name']: p['team'] for p in m['lobby']['players']}
        own = next((p['team'] for p in m['lobby']['players'] if p.get('is_player')), 'blue')
        for e in ev:
            if e['kind'] in ('elim', 'death') and e['status'] in ('confirmed', 'unverified') and e['source'] != 'scoreboard':
                who = e.get('detail')
                tot['who_total'] += 1
                if who in team_of and team_of[who] != own:
                    tot['who_ok'] += 1
                elif who and (who.lower() in ('hazard', 'self') or (e['kind'] == 'death' and team_of.get(who) == own)):
                    tot['who_ok'] += 1
                else:
                    fails.append(f"{tag}: {e['kind']} at {(e['t_ms']-m['started_ms'])//1000}s names {who!r} (raw {e.get('raw_detail')!r})")
        # Names
        board_names = []
        for r in m.get('roster_reads', []):
            for row in r['rows']:
                if row.get('name'):
                    board_names.append(clean_board(row['name']).upper())
        def norm(x):
            return ''.join(c for c in x.upper() if c.isalnum()).replace('I', 'L').replace('0', 'O')
        raw_board = [norm(row['name']) for r in m.get('roster_reads', []) for row in r['rows'] if row.get('name')]
        bc = Counter(board_names)
        players = m['lobby']['players']
        claimed = set()
        for p in players:
            up = p['name'].upper()
            close = [b for b in bc if sim(up, b) >= 0.6 or up in b]
            if not close:
                tot['name_unscored'] += 1
                continue
            tot['name_total'] += 1
            if up in bc or any(b.endswith(' ' + up) for b in bc) or any(rb.endswith(norm(up)) for rb in raw_board):
                tot['name_ok'] += 1
                claimed.add(up)
            else:
                best = max(close, key=lambda b: (bc[b], sim(up, b)))
                fails.append(f"{tag}: name {p['name']!r} [{p['team']}] board says {best!r} ({bc[best]}x)")
            claimed.update(close)
        # Teams: expected 3 per team
        def conc(t):
            ps = [p for p in players if p['team'] == t]
            pts = sorted(set([m['started_ms']] + [p['joined_ms'] for p in ps if p['joined_ms']] + [p['left_ms'] - 1 for p in ps if p['left_ms']]))
            return max(sum(1 for p in ps if (p['joined_ms'] or 0) <= x and (p['left_ms'] is None or p['left_ms'] > x)) for x in pts)
        teams = {t: conc(t) for t in set(p['team'] for p in players)}
        for t, n in teams.items():
            tot['team_slots'] += 3
            tot['team_ok'] += min(n, 3)
            if n != 3:
                fails.append(f"{tag}: team {t} has {n} players: {[p['name'] for p in players if p['team']==t]}")
        for b, n in bc.items():
            if n >= 2 and b not in claimed and len(b) >= 3 and not any(sim(b, c) >= 0.75 for c in claimed):
                fails.append(f"{tag}: board name {b!r} ({n}x) matches no player")
    r = s.get('ranked')
    if r:
        tot['rs_total'] += 1
        # A placement or end the RS settled (Seoul: read 6th, the RS fits 7th) is healed, not missed.
        if r.get('check') in ('agree', 'placement_corrected', 'end_corrected') and r.get('rs_after') is not None:
            tot['rs_ok'] += 1
        else:
            fails.append(f"{sid}: RS check {r.get('check')} note {r.get('note')}")

def pct(a, b):
    return f"{tot[a]}/{tot[b]} = {100*tot[a]/max(1,tot[b]):.1f}%"
print('elims ', pct('elim_ok', 'elim_truth'))
print('deaths', pct('death_ok', 'death_truth'))
print('names ', pct('name_ok', 'name_total'), f"(unscored {tot['name_unscored']})")
print('teams ', pct('team_ok', 'team_slots'))
print('rs    ', pct('rs_ok', 'rs_total'))
print('who   ', pct('who_ok', 'who_total'))
print('events before recording (not counted):', tot['elim_prerec'], 'elims', tot['death_prerec'], 'deaths')
allok = tot['elim_ok'] + tot['death_ok'] + tot['name_ok'] + tot['rs_ok']
allt = tot['elim_truth'] + tot['death_truth'] + tot['name_total'] + tot['rs_total']
print(f"overall {allok}/{allt} = {100*allok/max(1,allt):.1f}%")
for x in fails:
    print(' -', x)
