"""Review a divergent pull or an uncommitted draft in the native UI. Only the disposable fixture uses system Git."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

draft = "--draft" in sys.argv
automatic = "--auto" in sys.argv
here = Path(__file__).resolve().parent
work = Path(tempfile.mkdtemp(prefix="otter-git-merge-"))
source = work / "source"
server = work / "upstream.git"
(source / "Notes").mkdir(parents=True)
(source / ".otter").mkdir()
version = json.loads((here / "lib_clean/metadata.json").read_text())["version"]


def git(*args, cwd=source):
    return subprocess.check_output(["git", "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false", *args],
        cwd=cwd, text=True, env=dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")).strip()


def note(i, title):
    key = f"aaaaaa00-0000-4000-8000-{i:012}"
    stamp = "1970-01-01T00:00:01Z"
    return dict(id=key, title=title, filename=key + ".xml", createdAt=stamp, updatedAt=stamp, parentId=None)


def save(revision, title, time):
    notes = [note(1, "发布计划"), note(2, title), note(3, "会议记录")]
    (source / "metadata.json").write_text(json.dumps(dict(version=version, notes=notes, trash=[]), ensure_ascii=False, indent=2))
    for i, item in enumerate(notes):
        content = f"<h2>上线安排</h2>\n<p>周五{time}发布。</p>\n<p>提前一天完成测试。</p>" if i == 0 else "<p>示例正文</p>"
        name = "说明" if i == 1 else item["title"]
        (source / "Notes" / item["filename"]).write_text(f"<title>{name}</title>\n{content}\n")
    if revision is None:
        return
    git("add", "Notes", "metadata.json", ".gitignore", ".gitattributes")
    git("commit", "-m", revision)
    return git("rev-parse", "HEAD")


git("init", "--bare", "-b", "main", str(server))
git("init", "-b", "main")
git("config", "user.name", "UI Test")
git("config", "user.email", "test@example.invalid")
git("remote", "add", "origin", str(server))
(source / ".gitignore").write_text("/.otter/\n")
(source / ".gitattributes").write_text("".join(f"/{a}/** filter=lfs diff=lfs merge=lfs -text\n" for a in ["Images", "Files", "Drawings"]))
(source / ".otter/preferences.json").write_text(json.dumps(dict(language="zh", english=False, quick_hotkey=False, appearance="light")))
local = save("base", "说明", "中午 12 点")
git("switch", "-c", "remote")
remote = save("remote", "产品使用指南", "下午 2 点")
git("push", "origin", "HEAD:main")
git("switch", "main")
if automatic:
    (source / ".otter/git.json").write_text(json.dumps(dict(remote=str(server), auto_pull_minutes=1)))
if draft:
    save(None, "产品说明", "上午 10 点")
elif automatic:
    path = source / "Notes" / note(1, "")["filename"]
    path.write_text(path.read_text().replace("提前一天", "提前两天"))
else:
    local = save("local", "产品说明", "上午 10 点")

result = "周五上午 10 点内测，下午 2 点正式发布。"
script = work / "merge.txt"
steps = """resize 1280 860
wait 1600
move 1220 800
"""
if automatic:
    steps += "idle 62000\nshot automatic\n"
steps += "click 110 98\nwait 1100\n"
if not automatic:
    steps += "click 430 70\nwait 500\n"
steps += "shot incoming\n"
if draft or not automatic:
    steps += f"""check-merge-windows peer
click 402 830
wait 1200
click 437 830
wait 1100
check-merge-windows cancelled
click 402 830
wait 1200
move 1220 800
shot paused
click 1180 828
wait 400
shot edit
resize 810 660
wait 400
shot narrow
resize 1280 860
wait 400
click 660 446
key cmd-a
type {result}
wait 300
shot entered
check-merge-windows protected
click 1212 828
wait 300
click 332 828
wait 300
click 430 70
wait 500
shot title
click 1208 206
wait 300
click 1212 828
wait 300
shot review
{"click 1204 830" if draft else "check-merge-windows submit"}
wait 1500
shot merged
"""
script.write_text(steps)
run = work / "run"
subprocess.run([sys.executable, str(here / "run.py"), str(script), str(source), str(run)],
               check=True, timeout=120 if automatic else 60, env=dict(os.environ, FDL_NOBLINK="1"))
lib = run / "lib"
log = (run / "log").read_text()
assert "panicked" not in log, log
for step in steps.splitlines():
    if step.startswith("check-merge-windows "):
        assert f"merge-windows: {step.split()[1]} checked" in log, log
assert git("rev-parse", "main", cwd=server) == remote
if draft or automatic:
    assert git("rev-parse", "HEAD", cwd=lib) == remote
    assert not git("diff", "--cached", "--name-only", cwd=lib)
    assert git("diff", "--name-only", cwd=lib) == "Notes/" + note(1, "")["filename"]
else:
    assert git("show", "-s", "--format=%P", "HEAD", cwd=lib) == f"{local} {remote}"
    assert not git("status", "--porcelain", "--untracked-files=no", cwd=lib)
notes = json.loads((lib / "metadata.json").read_text())["notes"]
assert notes[1]["title"] == "产品使用指南"
body = (lib / "Notes" / notes[0]["filename"]).read_text()
if automatic and not draft:
    assert "周五下午 2 点发布。" in body and "提前两天完成测试。" in body
    print(f"Automatic pull with independent edits verified. Screenshots in {run}")
else:
    assert f"<p>{result}</p>" in body and "提前一天完成测试。" in body
    mode = "uncommitted draft" if draft else "merge commit"
    print(f"Pull, manual edit, defer/resume, title choice and {mode} verified. Screenshots in {run}")
