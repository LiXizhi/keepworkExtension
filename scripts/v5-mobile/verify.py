"""Offline V5 vectors and strict checkpoint comparison. No instrumentation implied."""
import argparse
import csv
import json
import re
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / "scripts/v5-mobile/fixtures"
PLATFORMS = ("android", "ios")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "duplicate JSON key")
        result[key] = value
    return result


def read(path):
    return json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique)


def load_cases():
    data = read(DATA / "scenarios.json")
    cases = {}
    for case in data:
        cid = case["id"]
        require(cid not in cases and cid.split(".")[0] == case["scene"], "duplicate or misplaced " + cid)
        require(case["given"] and case["given"].get("platform", "ios") in PLATFORMS, cid)
        require(case["steps"] and all(step["event"] and step["expect"] for step in case["steps"]), cid)
        cases[cid] = case
    return cases


def subset(cases, platform):
    return {k: v for k, v in cases.items() if v["given"].get("platform",platform) == platform}


def table(path):
    with path.open(encoding="utf-8-sig", newline="") as f:
        return list(csv.DictReader(f))


def matrix(cases, design):
    rows = table(DATA / "matrix.csv")
    require(len(rows) == 48 and Counter(x["优先级"] for x in rows) == {"P0":33,"P1":15}, "matrix priorities")
    require([x["场景编号"] for x in rows] == [f"{i:02}.{j}" for i in range(1,17) for j in (1,2,3)], "scene numbering")
    for platform in PLATFORMS:
        ids = {case["scene"] for case in subset(cases,platform).values()}
        require(len(ids)==48 and ids=={x["原型ID"] for x in rows}, "missing scenes on "+platform)
    for row in rows:
        require(all(row[k] for k in ["测试步骤","通过条件","Android 核查点","iOS 核查点"]),row["场景编号"])
        require(row["Android 结果"] == row["iOS 结果"] == "待验","matrix is a pending template")
        require(row["对应原型"].endswith("#"+row["原型ID"]),row["场景编号"])
    if design:
        original = table(design/"实施计划/V5-场景验收.csv")
        require(rows == original,"source CSV changed")
        board = (design/"scenes.js").read_text().split("const allShots=")[0]
        pairs = re.findall(r"^  \['([^']+)','([^']+)'",board,flags=re.M)
        require(pairs == [(x["原型ID"],x["场景"]) for x in rows], "prototype id or title drift")
        require(len({r["对应设计"] for r in rows})==16, "board count")
        for row in rows:
            for key in ["对应设计","对应原型"]:
                require((design/"实施计划"/row[key].split("#")[0]).is_file(),row["场景编号"]+" "+key)
    return rows


def check_invariants(cases):
    for cid,case in cases.items():
        scene, given = case["scene"], case["given"]
        for step in case["steps"]:
            e = step["expect"]
            if "buttons" in e:
                n = len(e["buttons"])
                require(e["iconBoxes"]==[[20,20]]*n and e["hitBoxes"]==[[44,44]]*n and e["barHeight"]==44,cid)
            if "side" in given and "safeWidth" in given and "panel" in e:
                w = min(188,given["safeWidth"]-max(144,given["pet"])-30)
                side = "right" if given["side"]=="left" else "left"
                require(e["panel"]==("fallback" if w<136 else side) and (w<136 or e["width"]==w),cid)
            if cid.endswith(".swipe"):
                require(e["commits"]==e["starts"]==e["uploads"]==0 and e["current"]=="A",cid)
            if scene in ("login","website","return","expired","blocked","welcome","permission"):
                require(all(e[key]==0 for key in ("starts","micRequests","tickets","captures","uploads","writes")),cid)
            if scene=="micAccess" and step["event"].startswith("permission:"):
                require(e["starts"]==e["captures"]==e["uploads"]==0,cid)
            if scene=="dispatch":
                require(e.get("writes",0)<=1,cid)
        if scene=="failed" and "requests" in given:
            committed = "A"
            cancelled = False
            for step in case["steps"]:
                cancelled |= step["event"]=="cancel:C2"
                if step["event"]=="ok:C2" and not cancelled:
                    committed = "C"
                e = step["expect"]
                require(all(e[k]==committed for k in ("current","labels","record","subscription","taskTarget"))
                        and e["draft"]=="d"+committed and e["bubble"]=="b"+committed and
                        e["starts"]==e["uploads"]==0,cid)
    for name, count, size in [("targets",7,9),("receipts",10,7)]:
        lines = [line.split("\t") for line in (DATA/(name+".tsv")).read_text().splitlines()[1:]]
        require(len(lines)==len({r[0] for r in lines})==count,name)
        for row in lines:
            require(len(row)==size,name)
            if name=="targets":
                expected=[all(row[i]==lines[0][i] for i in (1,2,6)), row[1:7]==lines[0][1:7]]
            else:
                ack=row[1]=="r1" and row[2] in {"accepted","completed","queued","running","submitted"}
                expected=[ack, not ack and row[2]!="rejected", ack and row[3]=="d1"]
            require(row[-len(expected):]==[str(v).lower() for v in expected],row[0])


def compare(expected, actual, path):
    require(type(expected) is type(actual),path+" type")
    if isinstance(expected,dict):
        require(expected.keys()==actual.keys(),path+" fields")
        for key,value in expected.items():
            compare(value,actual[key],path+"."+key)
    elif isinstance(expected,list):
        require(len(expected)==len(actual),path+" length")
        for i,value in enumerate(expected):
            compare(value,actual[i],f"{path}[{i}]")
    else:
        require(expected==actual,path+" mismatch")


def verify_observations(cases, platform, report):
    require(set(report)=={"platform","build","source","cases"} and report["platform"]==platform,"report platform or keys")
    require(isinstance(report["build"],str) and report["build"].strip() and
            report["source"] in ("offline","simulator","device"),"missing provenance")
    expected = subset(cases,platform)
    require(isinstance(report["cases"],dict) and expected.keys()==report["cases"].keys(),"incomplete or extra case IDs")
    for cid,case in expected.items():
        steps = [{"event":s["event"],"observed":s["expect"]} for s in case["steps"]]
        compare(steps,report["cases"][cid],cid)


def pending(rows, cases):
    # Emit a fresh evidence template on stdout, leaving the source design untouched.
    import sys
    writer = csv.writer(sys.stdout)
    writer.writerow(["编号","平台","优先级","场景","工作包","样例 ID","步骤","本端核查点","预期","验收状态",
                     "构建","设备及系统","脱敏作用域","实测","异常","回退证据","证据引用"])
    for row in rows:
        for platform, label in (("android","Android"),("ios","iOS")):
            ids = [k for k,v in subset(cases,platform).items() if v["scene"]==row["原型ID"]]
            writer.writerow([row["场景编号"],label,row["优先级"],row["场景"],row["工作包"]," ".join(ids),
                             row["测试步骤"],row[label+" 核查点"],row["通过条件"],"待验"]+[""]*7)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--design",type=Path)
    parser.add_argument("--observations",type=Path)
    parser.add_argument("--platform",choices=PLATFORMS)
    parser.add_argument("--pending", action="store_true")
    args = parser.parse_args()
    if args.pending and args.observations:
        parser.error("--pending cannot verify observations")
    if bool(args.platform)!=bool(args.observations):
        parser.error("--platform and --observations must be supplied together")
    cases = load_cases()
    rows = matrix(cases,args.design)
    check_invariants(cases)
    if args.pending:
        return pending(rows,cases)
    print("FIXTURES ONLY",len(rows),"scenes",len(cases),"vectors",sum(len(c["steps"]) for c in cases.values()),"steps")
    for p in PLATFORMS:
        print(p,len(subset(cases,p)),"applicable vectors")
    if args.observations:
        verify_observations(cases,args.platform,read(args.observations))
        print("OBSERVATIONS MATCH",args.platform,"(provenance and release evidence require separate review)")


if __name__=="__main__":
    try:
        main()
    except (KeyError,ValueError,TypeError,OSError) as error:
        raise SystemExit("FAIL "+str(error))
