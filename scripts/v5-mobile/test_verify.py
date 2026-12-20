"""Synthetic traces, deliberately corrupted. Never written as app observations."""
from copy import deepcopy
import unittest
import verify


class Checkpoints(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.data = verify.load_cases()
        cls.trace = {
            "platform":"android", "build":"synthetic", "source":"offline",
            "cases":{cid:[{"event":s["event"],"observed":s["expect"]} for s in c["steps"]]
                     for cid,c in verify.subset(cls.data,"android").items()}
        }

    def check(self, trace):
        verify.verify_observations(self.data,"android",trace)

    def test_synthetic(self):
        self.check(self.trace)

    def test_side_effects(self):
        for cid,index,key,value in [
            ("open.expanded",1,"iconBoxes",[[20,20],[20,20],[18,18]]),
            ("ws.393-160-right",0,"panel","right"),
            ("sid.swipe",4,"commits",1),
            ("website.baifan-full",-1,"authUpdates",2),
            ("return.same",1,"starts",1),
            ("micAccess.allow",2,"captures",1),
            ("micAccess.deny",2,"keyboard",False),
            ("permission.android",-1,"overlayWindows",1),
            ("failed.late",-1,"draft","dB"),
            ("failed.failed",-1,"current","B"),
            ("expired.rotate",-1,"login","u1"),
            ("dispatch.lost",4,"writes",2),
            ("dispatch.edited",-1,"draft",None),
            ("failed.sync-401",0,"fallbackReads",1),
            ("failed.sync-404-session",0,"fallbackReads",1),
            ("return.same",0,"starts",False)
        ]:
            with self.subTest(case=cid,key=key):
                trace = deepcopy(self.trace)
                trace["cases"][cid][index]["observed"][key] = value
                with self.assertRaisesRegex(ValueError,cid):
                    self.check(trace)

    def test_order_completeness_and_platform(self):
        for mutate in (lambda r:r["cases"].pop("micAccess.allow"),
                       lambda r:r["cases"]["dispatch.edited"].pop(),
                       lambda r:r["cases"]["failed.late"].reverse(),
                       lambda r:r.update(platform="ios"),
                       lambda r:r.update(build="")):
            trace = deepcopy(self.trace)
            mutate(trace)
            with self.assertRaises(ValueError):
                self.check(trace)

    def test_duplicate_json_keys(self):
        with self.assertRaises(ValueError):
            verify.unique([("x",1),("x",2)])


if __name__=="__main__":
    unittest.main(verbosity=2)
