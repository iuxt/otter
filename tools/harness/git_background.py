"""Check navigation and autosave while manual push and pull wait for a loopback remote."""
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import threading
import time

here = Path(__file__).resolve().parent
seed = runpy.run_path(str(here / "git_sync.py"))
source = seed["lib"]
work = Path(tempfile.mkdtemp(prefix="otter-git-background-"))
note = Path("Notes") / f"{seed['doc_id']}.xml"


class Remote(BaseHTTPRequestHandler):
    def do_GET(self):
        # Opening Git changes first checks counts. Delay only the explicit action.
        if self.server.checked:
            time.sleep(3)
            self.server.saved.append((self.path, "TYPED" in (run / "lib" / note).read_text()))
        self.server.checked = True
        self.send_error(503)


for action, x, service in [("push", 401, "git-receive-pack"), ("pull", 434, "git-upload-pack")]:
    run = work / action
    script = work / f"{action}.txt"
    script.write_text(f"""resize 1280 860
wait 1400
click 110 98
wait 1000
click {x} 113
wait 150
click {x} 113
wait 200
click 110 166
wait 200
click 430 229
type TYPED
wait 1000
shot editing
wait 2300
shot error-toast
""")
    with HTTPServer(("127.0.0.1", 0), Remote) as remote:
        remote.checked = False
        remote.saved = []
        url = f"http://127.0.0.1:{remote.server_port}/notes.git"
        settings = source / ".otter/git.json"
        config = json.loads(settings.read_text())
        mirror = source / ".git/config"
        mirror.write_text(mirror.read_text().replace(config["remote"], url))
        settings.write_text(json.dumps(dict(remote=url)))
        threading.Thread(target=remote.serve_forever, daemon=True).start()
        try:
            subprocess.run([sys.executable, str(here / "run.py"), str(script), str(source), str(run)],
                           check=True, timeout=40, env=dict(os.environ, FDL_NOBLINK="1"))
        finally:
            remote.shutdown()
        assert remote.saved == [(f"/notes.git/info/refs?service={service}", True)], (action, remote.saved, work)
        assert "panicked" not in (run / "log").read_text()
print(f"Navigation and autosave during push and pull verified. Screenshots in {work}")
