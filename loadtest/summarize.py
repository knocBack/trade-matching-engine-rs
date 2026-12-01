"""Summarise loadtest/run.sh output: python3 loadtest/summarize.py <output-dir>."""
import json,sys,glob,re,os
D=sys.argv[1]; dur=20.0  # measured seconds per stage (DURATION_SECONDS default)
rows=[]
for f in sorted(glob.glob(D+"/rate-*.k6.json"),key=lambda p:int(re.search(r"rate-(\d+)",p).group(1))):
    rate=int(re.search(r"rate-(\d+)",f).group(1))
    m=json.load(open(f))["metrics"]
    dd=m["http_req_duration{scenario:measure}"]
    cnt=m["http_reqs{scenario:measure}"]["count"]
    dropped=m.get("dropped_iterations{scenario:measure}",{}).get("count",0)
    s=json.load(open(f.replace(".k6.json",".server.json")))
    rows.append((rate,cnt,cnt/dur,m["status_200{scenario:measure}"]["count"],m["status_503{scenario:measure}"]["count"],m["status_other{scenario:measure}"]["count"],dropped,dd["med"],dd["p(90)"],dd["p(99)"],dd["p(99.9)"],dd["max"],s["queue_high_water"],s["overload"],s["abnormal_engine_exits"],s["commands_admitted"],s["commands_completed"]))
print("rate | completed | achieved/s | 200 | 503 | other | dropped | p50 | p90 | p99 | p99.9 | max | q_hw | overload | admitted | completed(server)")
for r in rows: print(" | ".join(f"{x:.3f}" if isinstance(x,float) else str(x) for x in r))
