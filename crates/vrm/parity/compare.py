import json, sys, math
a = json.load(open(sys.argv[1])); b = json.load(open(sys.argv[2]))
assert a['nodes'] == b['nodes'], ('node sets differ', len(a['nodes']), len(b['nodes']))
humanoid = set(b['humanoid'])
worst_all = 0
for clip in a['clips']:
    row = []
    for f in a['clips'][clip]:
        pa, pb = a['clips'][clip][f], b['clips'][clip][f]
        d = [math.dist(x, y) for x, y in zip(pa, pb)]
        hd = [di for di, n in zip(d, a['nodes']) if n in humanoid] or [0]
        sd = [di for di, n in zip(d, a['nodes']) if n not in humanoid] or [0]
        row.append(f"f{f}: body {max(hd)*1000:.2f} hair {max(sd)*1000:.2f}")
        worst_all = max(worst_all, max(d))
    print(f"{clip:22} " + " | ".join(row))
print(f"worst deviation {worst_all*1000:.3f} mm over {len(a['nodes'])} nodes")
