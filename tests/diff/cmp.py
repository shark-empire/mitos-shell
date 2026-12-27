#!/usr/bin/env python3
"""Differential test harness: runs each section of a corpus file with bash and with mitos-shell
and compares standard output, standard error and the exit status.

A corpus file is a list of sections; a section starts with a line `#--- name` and runs to the
next such line. Each section is a script that is run as a file (default), as `-c` text, or on
standard input.

    cmp.py [--mitos PATH] [--mode file|c|stdin] [--bash PATH] [-v] [-k PATTERN] corpus...
"""
import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile


def sections(path):
    name = None
    body = []
    out = []
    with open(path, encoding="utf-8", errors="surrogateescape") as f:
        for line in f:
            if line.startswith("#--- "):
                if name is not None:
                    out.append((name, "".join(body)))
                name = line[5:].strip()
                body = []
            else:
                body.append(line)
    if name is not None:
        out.append((name, "".join(body)))
    return out


def run(shell, base_name, script, mode, extra_env):
    d = tempfile.mkdtemp(prefix="cmp")
    try:
        env = {"PATH": "/usr/bin:/bin", "HOME": "/tmp", "LC_ALL": "C.UTF-8"}
        env.update(extra_env)
        path = os.path.join(d, "s.sh")
        with open(path, "w", encoding="utf-8", errors="surrogateescape") as f:
            f.write(script)
        if mode == "file":
            cmd, stdin = [shell, "s.sh"], subprocess.DEVNULL
            data = None
        elif mode == "c":
            cmd, stdin, data = [shell, "-c", script], subprocess.DEVNULL, None
        else:
            cmd, stdin, data = [shell], subprocess.PIPE, script.encode("utf-8", "surrogateescape")
        try:
            p = subprocess.run(cmd, cwd=d, env=env, input=data, stdin=None if data is not None else stdin,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=20)
            rc, out, err = p.returncode, p.stdout, p.stderr
        except subprocess.TimeoutExpired as e:
            rc, out, err = 999, e.stdout or b"", (e.stderr or b"") + b"<timeout>"
        norm = lambda b: normalize(b.decode("utf-8", "surrogateescape"), d, base_name)
        return rc, norm(out), norm(err)
    finally:
        shutil.rmtree(d, ignore_errors=True)


def normalize(text, d, base_name):
    text = text.replace(d, "$D")
    text = re.sub(r"/tmp/cmp[A-Za-z0-9_]+", "$D", text)
    text = re.sub(r"(?m)^(%s|mitos-shell|bash): " % re.escape(base_name), "SH: ", text)
    text = text.replace(base_name + ":", "SH:")
    text = re.sub(r"\b(mitos-shell|bash)\b: ", "SH: ", text)
    return text


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--mitos", default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "target", "release", "mitos-shell"))
    ap.add_argument("--bash", default="/usr/bin/bash")
    ap.add_argument("--mode", default="file", choices=["file", "c", "stdin"])
    ap.add_argument("-v", action="store_true", help="show passing sections too")
    ap.add_argument("-k", default=None, help="only sections whose name contains this")
    ap.add_argument("--max", type=int, default=60, help="stop printing after this many failures")
    ap.add_argument("corpus", nargs="+")
    args = ap.parse_args()
    total = failed = 0
    shown = 0
    for corpus in args.corpus:
        for name, script in sections(corpus):
            if args.k and args.k not in name:
                continue
            total += 1
            a = run(args.bash, "bash", script, args.mode, {})
            b = run(args.mitos, "mitos-shell", script, args.mode, {})
            if a == b:
                if args.v:
                    print("ok   %s %s" % (os.path.basename(corpus), name))
                continue
            failed += 1
            if shown >= args.max:
                continue
            shown += 1
            print("FAIL %s %s" % (os.path.basename(corpus), name))
            print("  script: " + script.strip().replace("\n", "\n          ")[:600])
            for label, x, y in (("status", a[0], b[0]), ("stdout", a[1], b[1]), ("stderr", a[2], b[2])):
                if x != y:
                    print("  %s differs:\n    bash : %r\n    mitos: %r" % (label, x if label == "status" else x[:500], y if label == "status" else y[:500]))
    print("%d sections, %d differ" % (total, failed))
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
