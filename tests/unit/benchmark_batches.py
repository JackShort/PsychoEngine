"""Exercise interrupted GPU qualification using a local idempotent receipt fixture."""
import contextlib
import gzip
import io
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).resolve().parents[2]/"scripts"))
import benchmark as bench


class BatchTests(unittest.TestCase):
    def test_resume(self):
        with tempfile.TemporaryDirectory() as tmp, contextlib.redirect_stdout(io.StringIO()):
            root=Path(tmp)
            out=root/"report"
            args=SimpleNamespace(receipt=root,out=out,engine=root/"engine",profiles=["standard","compact"],
                scale=None,cold=1,warm=2,shot=["courtyard"],pairs=64,seconds=60,batch=2,notes="fixture")
            bench.write(root/"author.json",dict(build="app",session="fixture",revision="r",verification=dict(manifestSha256="seal")))
            sources={}
            fetches=[]
            class Engine:
                def __call__(self,op,requestKey,**fields):
                    if requestKey not in sources:
                        doc=dict(operation=op,profile=fields["profile"],build=fields["build"],seal="seal",
                            request=fields,metrics=dict(maxScale=.92 if len(sources)%4==1 else .72),
                            verdict="pass",checks=[{"assert":k,"pass":True}
                              for k in ["wire","firstMs","profile","simulation.progress"]])
                        sources[requestKey]=json.dumps(doc).encode()
                    assert json.loads(sources[requestKey])["request"]==fields
                    return dict(evidence=requestKey,verdict="pass")
            def fetch(c,key):
                fetches.append(key)
                return sources[key]
            def run():
                with patch.object(bench,"Client",return_value=Engine()),patch.object(bench,"fetch",fetch):
                    bench.collect(args)
            run()
            self.assertEqual(len(sources),2)
            self.assertFalse((out/"summary.json").exists())
            # A corrupted copy is recovered through the stored evidence, not resampled.
            cold=out/"standard-cold-01.json.gz"
            cold.write_bytes(b"bad data")
            run()
            self.assertEqual(len(sources),4)
            self.assertEqual(len(fetches),5)
            self.assertEqual(json.loads(gzip.decompress(cold.read_bytes()))["verdict"],"pass")
            args.batch=3
            run()
            self.assertEqual(len(sources),7)
            self.assertFalse((out/"summary.json").exists())
            run()
            result=json.loads((out/"summary.json").read_bytes())
            self.assertEqual(len(result["runs"]),8)
            self.assertFalse(result["fullProtocol"])
            self.assertFalse(result["measuredChecksPass"])
            self.assertEqual([row["request"]["scale"] for buf in sources.values()
                if (row:=json.loads(buf))["operation"]=="gi.cost"],[.92,.92])
            run()
            self.assertEqual(len(sources),8)
            self.assertEqual(len(fetches),9)
            self.assertEqual(json.loads((out/"summary.json").read_bytes()),result)
            args.pairs=128
            with self.assertRaisesRegex(ValueError,"Different build or settings"):
                run()


if __name__=="__main__":
    unittest.main()
