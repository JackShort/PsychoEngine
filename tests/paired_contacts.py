"""Independent checks for matched movement receipts. No engine, keys or external media."""
from hashlib import sha256
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]/'tools'))
from compare_contacts import compare


class PairedContacts(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.folder = self.root / 'new' / 'standard'
        self.contact = dict(node='heel', support=3, since=1, solved=True, weight=1, contact=True,
                            worldSole=[0,0,0], rawSole=[1,0,0], anchor=[0,0,0])
        self.poses = [dict(tick=t, level='hill', cut=False, clip='walk', xyz=[0,0,t],
                       pelvis=.1*t, contacts=[self.contact.copy()], submitted=True, digest=str(t))
                      for t in (1,2)]
        self.stats = lambda n,x: dict(n=n,p50=x,p95=x,max=x)
        self.base = dict(schema=1,profile='standard',manifest='abc',player='player',entity='walker',
             route='travel',input='command',browser='a',levels=['hill'],cuts=[],submitted=2,ticks=2,
             horizon=2,outcomeTick=None,native='n',browserReplay='r',full=2,solved=2,anchors=1,
             anchorTravel=self.stats(2,0),clips=['walk'],toe=dict(raw=None,solved=None),
             sole=dict(raw=self.stats(2,1),solved=self.stats(2,0)),
             slide=dict(raw=self.stats(1,0),solved=self.stats(1,0)),
             replay=dict(mid=1,checkpoint='1',before='2',restored='2',after='2',identical=True))
        for build in ('old','new'):
            self.write(build)

    def write(self, build='new'):
        folder = self.root / build / 'standard'
        folder.mkdir(exist_ok=True,parents=True)
        (folder/'frame-2.png').write_bytes(b'local stub')
        data = json.dumps(self.poses).encode()
        (folder/'poses.json').write_bytes(data)
        frame = dict(tick=2,file='frame-2.png',sha256=sha256(b'local stub').hexdigest(),
                     clip='walk',level='hill',digest='2')
        report = dict(self.base,build=build,frames=[frame],poses=sha256(data).hexdigest())
        (folder/'receipt.json').write_text(json.dumps(report))

    def compare(self):
        return compare(self.root/'old', self.root/'new', 'practice', ['standard'])

    def test_match(self):
        summary, gallery = self.compare()
        self.assertEqual(summary['profiles']['standard']['matchingRoots'],2)
        self.assertEqual(len(gallery['assets']),2)

    def test_cut_splits_steps_even_for_same_support(self):
        self.poses[-1].update(cut=True, pelvis=.5)
        self.base.update(anchors=2, cuts=[2], slide=dict(raw=None,solved=None))
        self.write('old')
        self.write('new')
        summary, _ = self.compare()
        change=summary['profiles']['standard']['candidate']['pelvisChangeMetres']
        self.assertEqual(change['steps'],0)

    def test_pose_trace_seal(self):
        (self.folder/'poses.json').write_text('[]')
        with self.assertRaisesRegex(ValueError,'modified'):
            self.compare()

    def test_equal_waypoints_still_require_matching_inputs(self):
        self.base['input']='other'
        self.write()
        with self.assertRaisesRegex(ValueError,'Different input'):
            self.compare()

    def test_root_mismatch(self):
        self.poses[-1]['xyz'][0]=.01
        self.write()
        with self.assertRaisesRegex(ValueError,'Root'):
            self.compare()

    def test_restored_digest(self):
        self.base['replay']['checkpoint']='2'
        self.write()
        with self.assertRaisesRegex(ValueError,'checkpoint'):
            self.compare()

    def test_recompute_distances(self):
        self.poses[1]['contacts'][0]['worldSole']=[0,.005,0]
        self.write()
        with self.assertRaisesRegex(ValueError,'differs from pose'):
            self.compare()

    def test_frame_content(self):
        (self.folder/'frame-2.png').write_bytes(b'different')
        with self.assertRaisesRegex(ValueError,'hash mismatch'):
            self.compare()


if __name__=='__main__':
    unittest.main()
