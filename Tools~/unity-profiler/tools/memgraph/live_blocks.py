"""Offline accounting for owned allocator and graphics events, never a PSS estimate."""
from collections import Counter


def replay(identity, events):
    """One process per stream. IDs carry generation, aliases reference an existing ID.
    GPU release must denote actual retirement, not the destroy request.
    """
    live, aliases, seen = {}, {}, set()
    for seq, e in enumerate(events, 1):
        if e['process'] != identity or e['seq'] != seq:
            raise ValueError('different lifetime or event gap')
        kind, key = e['op'], e['id']
        if e['ok'] is False:
            continue
        if e['ok'] is not True:
            raise ValueError('unknown status')
        if kind == 'alias':
            if key in seen or e['owner'] not in live:
                raise ValueError('invalid alias')
            aliases[key] = e['owner']
            seen.add(key)
        elif kind == 'unbind':
            if aliases.pop(key, None) is None:
                raise ValueError('stale alias')
        elif kind == 'release':
            if key not in live or key in aliases.values():
                raise ValueError('stale block or unresolved ownership')
            del live[key]
        elif kind in ('allocate','resize'):
            if key in seen or type(e['requested'])!=int or e['requested']<=0:
                raise ValueError('duplicate generation or ambiguous size')
            if e['domain'] not in ('pool','block','gpu'):
                raise ValueError('unsupported accounting domain')
            if kind == 'resize':
                old=e['previous']
                if old not in live or old in aliases.values() or live[old]['domain']!=e['domain']:
                    raise ValueError('invalid resize')
                del live[old]
            if any(b['domain']==e['domain'] and b['handle']==e['handle'] for b in live.values()):
                raise ValueError('address still live')
            seen.add(key)
            live[key]=e
        else:
            raise ValueError('unknown event')
    totals=Counter()
    for e in live.values():
        totals[e['domain'],tuple(e.get('stack') or ['缺栈待查'])]+=e['requested']
    return totals
