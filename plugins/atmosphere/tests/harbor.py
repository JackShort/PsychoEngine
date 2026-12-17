"""Entry point for external shader tests. The stage has no plugin dependencies."""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "examples"))
from locations import SEATS, scene

EYE, FOCUS, FOV = SEATS["harbour"]
