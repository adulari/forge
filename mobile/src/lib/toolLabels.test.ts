import { describe, expect, it } from "vitest";

import { callHeadline, callVerb, readableArgs } from "./toolLabels";

describe("python kernel tool labels", () => {
  const args = JSON.stringify({ code: "# load\nimport pandas as pd\ndf = pd.read_csv('x.csv')" });

  it("says Python and shows the first code line", () => {
    expect(callVerb("python")).toBe("Python");
    expect(callHeadline("python", args, null)).toBe("import pandas as pd");
  });

  it("expands to the whole cell, not JSON-escaped code", () => {
    expect(readableArgs("python", args)).toEqual([
      { label: "code", text: "# load\nimport pandas as pd\ndf = pd.read_csv('x.csv')" },
    ]);
  });
});

describe("lsp and rename labels", () => {
  const rename = JSON.stringify({ path: "src/a.ts", line: 2, symbol: "add", new_name: "sum" });

  it("says Lookup with the readable op label", () => {
    const args = JSON.stringify({ op: "references", path: "src/math.ts", line: 3, symbol: "add" });
    expect(callVerb("lsp")).toBe("Lookup");
    expect(callHeadline("lsp", args, "3 references")).toBe("References to add · src/math.ts:3");
    expect(callHeadline("lsp", "{}", null)).toBe("lsp");
  });

  it("adds the file count once the rename result is known", () => {
    expect(callVerb("rename_symbol")).toBe("Rename");
    expect(callHeadline("rename_symbol", rename, null)).toBe("add -> sum");
    expect(callHeadline("rename_symbol", rename, "renamed add -> sum: 6 edits in 4 files")).toBe("add -> sum · 4 files");
    expect(callHeadline("rename_symbol", rename, "renamed add -> sum: 1 edit in 1 file")).toBe("add -> sum · 1 file");
    expect(callHeadline("rename_symbol", rename, "error: no symbol")).toBe("add -> sum");
    expect(callHeadline("rename_symbol", "{}", "renamed a -> b: 2 edits in 2 files")).toBe("rename_symbol · 2 files");
  });
});
