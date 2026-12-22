"""All runtime files and test identities live outside the checkout."""
import hashlib
import os
from pathlib import Path
import re

if not __debug__:
    raise RuntimeError("Assertions must be enabled for this test.")
HERE = Path(__file__).resolve().parent
APP = HERE.parents[1]
TOOLS = APP / ".toolchains"
ROOT = Path(os.environ["BAIFAN_TEST_OUT"]).resolve()
if ROOT.name != "emulator" or ROOT.is_relative_to(APP.parents[1]):
    raise ValueError("Use a dedicated emulator output directory outside the repository")
build = (APP / "cloud/build.gradle.kts").read_text()
CODE = int(re.search(r"versionCode = (\d+)", build)[1])
VERSION = re.search(r'versionName = "([^"]+)"', build)[1]
JAVA = APP / "cloud/src/main/java"
PACKAGE = Path("com/keepwork/mobile")
FIXTURE_SPEAKER = "S_EmulatorOnly"


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()
