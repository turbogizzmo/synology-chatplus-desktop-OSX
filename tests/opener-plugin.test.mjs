import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

// The plugin's page script runs in service views, where its command is denied:
// it cancelled new-tab links (attachments included) and nothing opened.
test("the opener plugin does not intercept link clicks in service pages", () => {
  const main = readFileSync("src-tauri/src/main.rs", "utf8");
  assert.doesNotMatch(main, /tauri_plugin_opener::init\(\)/);
  assert.doesNotMatch(main, /open_js_links_on_click\(\s*true/);
  assert.match(
    main,
    /tauri_plugin_opener::Builder::new\(\)\s*\.open_js_links_on_click\(false\)/,
  );
});
