"""Offline failure tests. Pass a complete local collection plan for the integration check."""
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

tool = Path(__file__).resolve().parents[1] / "tools" / "collect_presentation.py"
example = Path(sys.argv.pop()).resolve() if len(sys.argv) == 2 and not sys.argv[1].startswith("-") else None
sha = hashlib.sha256(b"record").hexdigest()


class Review(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.plan = dict(schema=1, games=[dict(id="demo", title="Example")],
            requirements=[dict(game="demo", build="b01", profile="compact", source="video", cases=["pass"])])
        self.out = self.root/"pack"

    def write(self, name, obj):
        path = self.root/name
        path.write_text(json.dumps(obj), encoding="utf8")
        return str(path)

    def call(self, code, *args):
        r = subprocess.run([sys.executable,"-B",str(tool),*args], cwd=self.root, capture_output=True, text=True)
        self.assertEqual(r.returncode,code,r.stdout+r.stderr)
        return json.loads(r.stderr if code == 2 else r.stdout)

    def collect(self, code):
        result = self.call(code,self.write("plan.json",self.plan),self.out)
        if code == 2:
            self.assertFalse(self.out.exists())
            self.assertFalse(list(self.root.glob(".review-*")))
        else:
            self.assertEqual(result,self.call(code,"--check",self.out))
            self.assertEqual(result["human"],"pending")
        return result

    def test_no_signoff_or_unrequested_inputs(self):
        for option in ("approval","human","script","publish"):
            self.plan[option] = True
            self.collect(2)
            del self.plan[option]
        path = self.root/"duplicate"
        path.write_text('{"schema":1,"schema":1}')
        self.call(2,path,self.out)
        self.plan["requirements"][0]["cases"] = ["../forbidden"]
        self.collect(2)

    def test_missing_cases_remain_visible(self):
        self.plan["title"] = "</script><script>throw Error(1)</script>"
        result = self.collect(3)
        self.assertEqual(result["machine"],"incomplete")
        self.assertTrue(any("video" in m["reason"] for m in result["missing"]))
        self.assertNotIn(self.plan["title"],(self.out/"index.html").read_text())
        self.call(2,self.root/"plan.json",self.out)
        (self.out/"unexpected").touch()
        self.call(2,"--check",self.out)

    def test_malformed_media_refused(self):
        self.plan["assets"] = [dict(game="demo",build="b01",profile="compact",case="pass",path="bad.png",sha256=sha)]
        (self.root/"bad.png").write_bytes(b"record")
        self.collect(2)
        self.plan["assets"][0]["path"] = "https://invalid.example/media.png"
        self.collect(2)

    def records(self):
        proof = dict(game="demo",build="b01",revision="r1",viewport=[200,200],actions=[],errors=[],
                     captures={"intro":dict(build="b01",sha256=sha,stateSha256=sha)})
        route = dict(name="intro",ticks=7,checks=[{"assert":"sample","pass":True}],stateDigest=sha,
            comparisons=[{"assert":"native."+k,"pass":True,"expected":sha,"observed":sha}
                         for k in ("status","receipts","recording")])
        claim = dict(build="b01",revision="r1",manifestSha256=sha,routes=[route],
                     launch=dict(id="demo",build="b01",title="Example"),device=proof)
        tested = dict(schema=1,collection=sha,browser="test",verifiedFiles=1,matchingRoutes=1,games={"demo":claim})
        verified = dict(kind="webgpu-collection",collectionSha256=sha,verified=1,
                        games=[dict(id="demo",player=dict(build="b01",verified=1,manifestSha256=sha))])
        self.write("proof.json",proof)
        self.plan["collections"] = [dict(label="Local",devices={"demo":"."},
            verification=self.write("v.json",verified),playtests=self.write("t.json",tested))]
        return tested

    def test_cross_build_evidence_refused(self):
        tested = self.records()
        tested["games"]["demo"]["build"] = "other"
        self.write("t.json", tested)
        self.collect(2)
        tested = self.records()
        tested["games"]["demo"]["device"]["viewport"] = [1, 2]
        self.write("t.json",tested)
        self.collect(2)

    def test_failed_route_preserved(self):
        tested = self.records()
        tested["games"]["demo"]["routes"][0]["checks"][0]["pass"] = False
        self.write("t.json",tested)
        result = self.collect(4)
        self.assertTrue(result["missing"])
        self.assertTrue(any("intro" in m["reason"] for m in result["failed"]))

    def test_wrong_motion_profile_refused(self):
        self.plan["motions"] = [dict(game="demo",build="b01",label="Study",root=".")]
        (self.root/"standard").mkdir()
        self.write("standard/result.json",dict(method=dict(compact=True)))
        self.collect(2)

    @unittest.skipUnless(example,"optional local evidence")
    def test_real_integrity_and_relative_links(self):
        plan = json.loads(example.read_bytes())
        def local(path):
            return str((example.parent/path).resolve())
        for col in plan["collections"]:
            col["devices"] = {g:local(d) for g,d in col["devices"].items()}
            for k in ("playtests","verification"):
                col[k] = local(col[k])
            for cue in col.get("cues",{}).values():
                cue["export"] = local(cue["export"])
        for study in plan.get("motions",[]):
            for k in ("root","export"):
                if k in study:
                    study[k] = local(study[k])
        for asset in plan.get("assets",[]):
            asset["path"] = local(asset["path"])
        self.plan = plan
        self.plan.pop("requirements",None)
        result = self.collect(0)
        self.assertGreater(result["media"],0)
        data = json.loads((self.out/"review.json").read_bytes())
        self.assertNotIn(str(example.parent),json.dumps(data))
        moved = self.out.rename(self.root/"Relocated pack")
        self.call(0,"--check",moved)
        item = next(i for i in data["items"] if i["source"] == "device")
        media = moved/item["file"]
        self.assertEqual(media.parent,moved/"media")
        self.assertEqual(hashlib.sha256(media.read_bytes()).hexdigest(),item["sha256"])
        media.write_bytes(media.read_bytes()[:-1])
        self.call(2,"--check",moved)
        # Change only a private copy of the source receipt.
        g,path = next(iter(self.plan["collections"][0]["devices"].items()))
        new = self.root/"device"
        new.mkdir()
        shutil.copyfile(Path(path)/"proof.json",new/"proof.json")
        self.plan["collections"][0]["devices"][g] = str(new)
        name = next(iter(json.loads((new/"proof.json").read_bytes())["captures"]))
        shutil.copyfile(Path(path)/(name+".png"),new/(name+".png"))
        (new/(name+".json")).write_text("{}")
        self.collect(2)
        # An agent-supplied case on another build cannot satisfy this request.
        self.plan = dict(schema=1, assets=[dict(game=g,build="b2",profile="standard",case=name,
            path=str(new/(name+".png")),sha256=hashlib.sha256((new/(name+".png")).read_bytes()).hexdigest())],
            requirements=[dict(game=g,build="b1",profile="standard",source="image",cases=[name])])
        self.assertEqual(self.collect(3)["missing"][0]["build"],"b1")


if __name__ == "__main__":
    unittest.main()
