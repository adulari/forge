"""Generates the workspaces of the navigation suite and grades them.

gen.py setup <task> <workspace>   write the workspace
gen.py solve <task> <workspace>   apply the reference solution
gen.py check <task> <workspace>   exit 0 when solved, else print "FAIL: ..." and exit 1

A rename is graded against the same tree generated with the new name, so a missed call and a call
of a same-named method on another type both fail.
"""

import ast
import pathlib
import random
import re
import subprocess
import sys

OLD, NEW = "close", "settle"
HANDLERS = 30
TYPES = ["Ledger", "Channel", "Batch"]
FACTORY = {"Ledger": "acquire_first", "Channel": "acquire_second", "Batch": "acquire_third"}
GROUP = {"Ledger": "pool_x", "Channel": "pool_y", "Batch": "pool_z"}
DESK = {"Ledger": "FrontDesk", "Channel": "BackDesk", "Batch": "SideDesk"}
# module -> (name it exports, function behind it)
EXPORTS = {
    "money": ("normalize", "money"),
    "text": ("normalize", "text"),
    "api": ("norm_amount", "money"),
    "labels": ("norm_label", "text"),
    "facade": ("tidy", "money"),
    "surface": ("clean", "text"),
    "legacy": ("normalize", "money"),
    "compat": ("normalize", "text"),
}


def rename_plan():
    rng = random.Random(7)
    return [
        [(rng.choice(TYPES), rng.choice(["local", "param", "field", "loop"])) for _ in range(3)]
        for _ in range(HANDLERS)
    ]


def refs_plan():
    rng = random.Random(11)
    return [[rng.choice(list(EXPORTS)) for _ in range(3)] for _ in range(HANDLERS)]


def camel(name):
    head, *rest = name.split("_")
    return head + "".join(p.title() for p in rest)


def py_rename(m):
    files = {"pyproject.toml": '[project]\nname = "shop"\nversion = "0.1.0"\n', "shop/__init__.py": ""}
    for t in TYPES:
        meth = m if t == "Ledger" else OLD
        files[f"shop/{t.lower()}.py"] = (
            f"class {t}:\n    def __init__(self, size: int) -> None:\n        self.size = size\n\n"
            f"    def {meth}(self) -> int:\n        self.size += 1\n        return self.size\n"
        )
    files["shop/till.py"] = (
        "from shop.ledger import Ledger\n\n\nclass Till(Ledger):\n"
        f"    def {m}(self) -> int:\n        return super().{m}() * 2\n"
    )
    src = "".join(f"from shop.{t.lower()} import {t}\n" for t in TYPES)
    for t in TYPES:
        src += f"\n\ndef {FACTORY[t]}(size: int) -> {t}:\n    return {t}(size)\n"
        src += f"\n\ndef {GROUP[t]}(size: int) -> list[{t}]:\n    return [{t}(n) for n in range(size)]\n"
        src += f"\n\nclass {DESK[t]}:\n    def __init__(self, size: int) -> None:\n        self.slot = {FACTORY[t]}(size)\n"
    files["shop/source.py"] = src
    for i, fns in enumerate(rename_plan()):
        imports, body = set(), ""
        for j, (t, kind) in enumerate(fns):
            c = m if t == "Ledger" else OLD
            if kind == "local":
                imports.add(f"from shop.source import {FACTORY[t]}")
                body += f"\n\ndef step_{j}(n: int) -> int:\n    item = {FACTORY[t]}(n)\n    return item.{c}()\n"
            elif kind == "param":
                imports.add(f"from shop.{t.lower()} import {t}")
                body += f"\n\ndef step_{j}(item: {t}) -> int:\n    return item.{c}() + {i}\n"
            elif kind == "field":
                imports.add(f"from shop.source import {DESK[t]}")
                body += f"\n\ndef step_{j}(desk: {DESK[t]}) -> int:\n    return desk.slot.{c}()\n"
            else:
                imports.add(f"from shop.source import {GROUP[t]}")
                body += f"\n\ndef step_{j}(n: int) -> int:\n    total = 0\n    for item in {GROUP[t]}(n):\n        total += item.{c}()\n    return total\n"
        files[f"shop/handler_{i:02}.py"] = "\n".join(sorted(imports)) + "\n" + body
    return files


def rs_rename(m):
    files = {"Cargo.toml": '[package]\nname = "shop"\nversion = "0.1.0"\nedition = "2021"\n'}
    for t in TYPES:
        meth = m if t == "Ledger" else OLD
        files[f"src/{t.lower()}.rs"] = (
            f"pub struct {t} {{\n    pub size: i64,\n}}\n\nimpl {t} {{\n    pub fn new(size: i64) -> Self {{\n"
            f"        Self {{ size }}\n    }}\n\n    pub fn {meth}(&mut self) -> i64 {{\n        self.size += 1;\n"
            "        self.size\n    }\n}\n"
        )
    src = "".join(f"use crate::{t.lower()}::{t};\n" for t in sorted(TYPES))
    for t in TYPES:
        src += f"\npub fn {FACTORY[t]}(size: i64) -> {t} {{\n    {t}::new(size)\n}}\n"
        src += f"\npub fn {GROUP[t]}(size: i64) -> Vec<{t}> {{\n    (0..size).map({t}::new).collect()\n}}\n"
        src += f"\npub struct {DESK[t]} {{\n    pub slot: {t},\n}}\n"
    files["src/source.rs"] = src
    mods = [t.lower() for t in TYPES] + ["source"]
    for i, fns in enumerate(rename_plan()):
        imports, body = set(), ""
        for j, (t, kind) in enumerate(fns):
            c = m if t == "Ledger" else OLD
            if kind == "local":
                imports.add(f"use crate::source::{FACTORY[t]};")
                body += f"\npub fn step_{j}(n: i64) -> i64 {{\n    let mut item = {FACTORY[t]}(n);\n    item.{c}()\n}}\n"
            elif kind == "param":
                imports.add(f"use crate::{t.lower()}::{t};")
                body += f"\npub fn step_{j}(item: &mut {t}) -> i64 {{\n    item.{c}() + {i}\n}}\n"
            elif kind == "field":
                imports.add(f"use crate::source::{DESK[t]};")
                body += f"\npub fn step_{j}(desk: &mut {DESK[t]}) -> i64 {{\n    desk.slot.{c}()\n}}\n"
            else:
                imports.add(f"use crate::source::{GROUP[t]};")
                body += f"\npub fn step_{j}(n: i64) -> i64 {{\n    {GROUP[t]}(n).iter_mut().map(|item| item.{c}()).sum()\n}}\n"
        files[f"src/handler_{i:02}.rs"] = "\n".join(sorted(imports)) + "\n" + body
        mods.append(f"handler_{i:02}")
    files["src/lib.rs"] = "".join(f"pub mod {x};\n" for x in sorted(mods))
    return files


TS_CONFIG = (
    '{\n  "compilerOptions": {\n    "strict": true,\n    "noEmit": true,\n    "target": "es2022",\n'
    '    "module": "nodenext",\n    "allowImportingTsExtensions": true,\n    "types": []\n  },\n'
    '  "include": ["src"]\n}\n'
)
TS_BASE = {
    "package.json": '{\n  "name": "shop",\n  "private": true,\n  "type": "module"\n}\n',
    "tsconfig.json": TS_CONFIG,
}


def ts_rename(m):
    files = dict(TS_BASE)
    for t in TYPES:
        meth = m if t == "Ledger" else OLD
        files[f"src/{t.lower()}.ts"] = (
            f"export class {t} {{\n  size: number;\n\n  constructor(size: number) {{\n    this.size = size;\n  }}\n\n"
            f"  {meth}(): number {{\n    this.size += 1;\n    return this.size;\n  }}\n}}\n"
        )
    files["src/till.ts"] = (
        'import { Ledger } from "./ledger.ts";\n\nexport class Till extends Ledger {\n'
        f"  override {m}(): number {{\n    return super.{m}() * 2;\n  }}\n}}\n"
    )
    src = "".join(f'import {{ {t} }} from "./{t.lower()}.ts";\n' for t in TYPES)
    for t in TYPES:
        src += f"\nexport function {camel(FACTORY[t])}(size: number) {{\n  return new {t}(size);\n}}\n"
        src += f"\nexport function {camel(GROUP[t])}(size: number) {{\n  return Array.from({{ length: size }}, (_, n) => new {t}(n));\n}}\n"
        src += f"\nexport class {DESK[t]} {{\n  slot = {camel(FACTORY[t])}(1);\n}}\n"
    files["src/source.ts"] = src
    for i, fns in enumerate(rename_plan()):
        imports, body = set(), ""
        for j, (t, kind) in enumerate(fns):
            c = m if t == "Ledger" else OLD
            if kind == "local":
                imports.add(f'import {{ {camel(FACTORY[t])} }} from "./source.ts";')
                body += f"\nexport function step{j}(n: number): number {{\n  const item = {camel(FACTORY[t])}(n);\n  return item.{c}();\n}}\n"
            elif kind == "param":
                imports.add(f'import type {{ {t} }} from "./{t.lower()}.ts";')
                body += f"\nexport function step{j}(item: {t}): number {{\n  return item.{c}() + {i};\n}}\n"
            elif kind == "field":
                imports.add(f'import type {{ {DESK[t]} }} from "./source.ts";')
                body += f"\nexport function step{j}(desk: {DESK[t]}): number {{\n  return desk.slot.{c}();\n}}\n"
            else:
                imports.add(f'import {{ {camel(GROUP[t])} }} from "./source.ts";')
                body += f"\nexport function step{j}(n: number): number {{\n  return {camel(GROUP[t])}(n).reduce((sum, item) => sum + item.{c}(), 0);\n}}\n"
        files[f"src/handler_{i:02}.ts"] = "\n".join(sorted(imports)) + "\n" + body
    return files


def call_expr(name, n, lang):
    return f"{camel(name) if lang == 'ts' else name}({n})"


def refs_handlers(lang, files, path, imp, fn):
    for i, mods in enumerate(refs_plan()):
        uses, body = [], ""
        for j, mod in enumerate(mods):
            name = EXPORTS[mod][0]
            local = f"{name}_{j}"
            uses.append(imp(mod, name, local))
            body += fn(j, call_expr(local, "n", lang))
        files[path(i)] = "\n".join(sorted(uses)) + "\n" + body


def py_refs(_=None):
    files = {
        "pyproject.toml": '[project]\nname = "shop"\nversion = "0.1.0"\n',
        "shop/__init__.py": "",
        "shop/money.py": "def normalize(value: int) -> int:\n    return value * 100\n",
        "shop/text.py": "def normalize(value: int) -> int:\n    return value % 7\n",
        "shop/api.py": "from shop.money import normalize as norm_amount\n\n__all__ = [\"norm_amount\"]\n",
        "shop/labels.py": "from shop.text import normalize as norm_label\n\n__all__ = [\"norm_label\"]\n",
        "shop/facade.py": "from shop.api import norm_amount as tidy\n\n__all__ = [\"tidy\"]\n",
        "shop/surface.py": "from shop.labels import norm_label as clean\n\n__all__ = [\"clean\"]\n",
        "shop/legacy.py": "from shop.facade import tidy as normalize\n\n__all__ = [\"normalize\"]\n",
        "shop/compat.py": "from shop.surface import clean as normalize\n\n__all__ = [\"normalize\"]\n",
    }
    refs_handlers(
        "py", files, lambda i: f"shop/handler_{i:02}.py",
        lambda mod, name, local: f"from shop.{mod} import {name} as {local}",
        lambda j, call: f"\n\ndef step_{j}(n: int) -> int:\n    return {call}\n",
    )
    return files


def rs_refs(_=None):
    chain = {
        "api": "money::normalize as norm_amount", "labels": "text::normalize as norm_label",
        "facade": "api::norm_amount as tidy", "surface": "labels::norm_label as clean",
        "legacy": "facade::tidy as normalize", "compat": "surface::clean as normalize",
    }
    files = {
        "Cargo.toml": '[package]\nname = "shop"\nversion = "0.1.0"\nedition = "2021"\n',
        "src/money.rs": "pub fn normalize(value: i64) -> i64 {\n    value * 100\n}\n",
        "src/text.rs": "pub fn normalize(value: i64) -> i64 {\n    value % 7\n}\n",
        **{f"src/{k}.rs": f"pub use crate::{v};\n" for k, v in chain.items()},
    }
    refs_handlers(
        "rs", files, lambda i: f"src/handler_{i:02}.rs",
        lambda mod, name, local: f"use crate::{mod}::{name} as {local};",
        lambda j, call: f"\npub fn step_{j}(n: i64) -> i64 {{\n    {call}\n}}\n",
    )
    mods = list(EXPORTS) + [f"handler_{i:02}" for i in range(HANDLERS)]
    files["src/lib.rs"] = "".join(f"pub mod {x};\n" for x in sorted(mods))
    return files


def ts_refs(_=None):
    chain = {
        "api": ("normalize", "normAmount", "money"), "labels": ("normalize", "normLabel", "text"),
        "facade": ("normAmount", "tidy", "api"), "surface": ("normLabel", "clean", "labels"),
        "legacy": ("tidy", "normalize", "facade"), "compat": ("clean", "normalize", "surface"),
    }
    files = {
        **TS_BASE,
        "src/money.ts": "export function normalize(value: number): number {\n  return value * 100;\n}\n",
        "src/text.ts": "export function normalize(value: number): number {\n  return value % 7;\n}\n",
        **{f"src/{k}.ts": f'export {{ {a} as {b} }} from "./{src}.ts";\n' for k, (a, b, src) in chain.items()},
    }
    refs_handlers(
        "ts", files, lambda i: f"src/handler_{i:02}.ts",
        lambda mod, name, local: f'import {{ {camel(name)} as {camel(local)} }} from "./{mod}.ts";',
        lambda j, call: f"\nexport function step{j}(n: number): number {{\n  return {call};\n}}\n",
    )
    return files


def expected_callers(lang):
    root, ext, step = {"py": ("shop", "py", "step_"), "rs": ("src", "rs", "step_"), "ts": ("src", "ts", "step")}[lang]
    return sorted(
        f"{root}/handler_{i:02}.{ext}:{step}{j}"
        for i, mods in enumerate(refs_plan())
        for j, mod in enumerate(mods)
        if EXPORTS[mod][1] == "money"
    )


# The library lives beside the workspace, where read_file may not look.
RATEKIT = {
    "ratekit/__init__.py": "from ratekit.client import Client\n\n__all__ = [\"Client\"]\n",
    "ratekit/client.py": (
        "from ratekit._policy import STANDARD as _default\n\n\nclass Client:\n"
        "    def __init__(self, policy=_default) -> None:\n        self.policy = policy\n\n"
        "    def backoff(self, attempt: int) -> int:\n"
        '        """Milliseconds to wait before retry number `attempt`, counted from 0."""\n'
        "        return self.policy.wait(attempt)\n"
    ),
    "ratekit/_policy.py": (
        "from ratekit._curve import stretch\n\n\nclass Policy:\n"
        "    def __init__(self, base: int, cap: int, grace: int) -> None:\n"
        "        self.base, self.cap, self.grace = base, cap, grace\n\n"
        "    def wait(self, attempt: int) -> int:\n        if attempt < self.grace:\n            return 0\n"
        "        return min(self.cap, stretch(self.base, attempt - self.grace))\n\n\n"
        "RELAXED = Policy(base=400, cap=90_000, grace=0)\nSTANDARD = Policy(base=130, cap=21_500, grace=2)\n"
    ),
    "ratekit/_curve.py": (
        "def stretch(base: int, step: int) -> int:\n    value = base\n    for n in range(step):\n"
        "        value = value * 7 // 4 + 11 * (n % 3)\n    return value\n"
    ),
}


def library_dir(workspace):
    return workspace.with_name(workspace.name + "-lib")


def py_library(workspace):
    lib = library_dir(workspace)
    return {
        "pyproject.toml": (
            '[project]\nname = "shop"\nversion = "0.1.0"\ndependencies = ["ratekit"]\n\n'
            f'[tool.pyright]\nextraPaths = ["{lib}"]\n\n[tool.ty.environment]\nextra-paths = ["{lib}"]\n'
        ),
        "env.sh": f'export PYTHONPATH="{lib}:$PWD"\n',
        "shop/__init__.py": "",
        "shop/fetch.py": (
            "from ratekit import Client\n\n\ndef retry_delays(count: int) -> list[int]:\n"
            "    client = Client()\n    return [client.backoff(n) for n in range(count)]\n"
        ),
        "shop/delay.py": "def local_delay(attempt: int) -> int:\n    raise NotImplementedError\n",
    }


DELAY_SOLUTION = (
    "def local_delay(attempt: int) -> int:\n    if attempt < 2:\n        return 0\n    value = 130\n"
    "    for n in range(attempt - 2):\n        value = value * 7 // 4 + 11 * (n % 3)\n    return min(21_500, value)\n"
)
LANG = {"python": "py", "rust": "rs", "typescript": "ts"}
RENAME = {"py": py_rename, "rs": rs_rename, "ts": ts_rename}
REFS = {"py": py_refs, "rs": rs_refs, "ts": ts_refs}


def write(root, files):
    for name, body in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(body)


def shape(path, text):
    if path.endswith(".py"):
        return ast.dump(ast.parse(text))
    return re.sub(r",(?=[)\]}])", "", re.sub(r"\s+", "", text))


def check_rename(workspace, lang):
    want, before = RENAME[lang](NEW), RENAME[lang](OLD)
    missed, wrong = [], []
    for name, body in want.items():
        if name.endswith((".toml", ".json")):
            continue
        path = workspace / name
        try:
            same = path.is_file() and shape(name, path.read_text()) == shape(name, body)
        except SyntaxError:
            same = False
        if not same:
            (wrong if before[name] == body else missed).append(name)
    if missed or wrong:
        return f"{len(missed)} files not renamed correctly {missed[:3]}, {len(wrong)} files that must not change did {wrong[:3]}"


def check_refs(workspace, lang):
    path = workspace / "callers.txt"
    if not path.is_file():
        return "callers.txt is missing"
    got = {line.strip().removeprefix("./") for line in path.read_text().splitlines() if line.strip()}
    want = set(expected_callers(lang))
    if got != want:
        return f"{len(want - got)} of {len(want)} callers missing, {len(got - want)} wrong"


def check_library(workspace):
    source = (workspace / "shop/delay.py").read_text()
    if "ratekit" in source:
        return "shop/delay.py still refers to ratekit"
    probe = "from ratekit import Client; from shop.delay import local_delay as d; c = Client().backoff; print([n for n in range(40) if d(n) != c(n)])"
    run = subprocess.run(
        [sys.executable, "-c", probe], cwd=workspace, capture_output=True, text=True,
        env={"PYTHONPATH": f"{library_dir(workspace)}:{workspace}", "PYTHONDONTWRITEBYTECODE": "1"},
    )
    if run.returncode:
        return "local_delay raised " + (run.stderr.strip().splitlines() or ["an error"])[-1]
    if run.stdout.strip() != "[]":
        return f"local_delay differs from ratekit at attempts {run.stdout.strip()}"


def main():
    action, task, workspace = sys.argv[1], sys.argv[2], pathlib.Path(sys.argv[3])
    language, kind = task.split("-", 1)
    lang = LANG[language]
    if action == "setup":
        if kind == "library":
            write(workspace, py_library(workspace))
            write(library_dir(workspace), RATEKIT)
        else:
            write(workspace, RENAME[lang](OLD) if kind == "rename" else REFS[lang]())
    elif action == "solve":
        if kind == "library":
            (workspace / "shop/delay.py").write_text(DELAY_SOLUTION)
        elif kind == "rename":
            write(workspace, RENAME[lang](NEW))
        else:
            (workspace / "callers.txt").write_text("\n".join(expected_callers(lang)) + "\n")
    else:
        problem = (
            check_library(workspace) if kind == "library"
            else check_rename(workspace, lang) if kind == "rename"
            else check_refs(workspace, lang)
        )
        if problem:
            sys.exit(f"FAIL: {problem}")


main()
