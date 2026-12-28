import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";
import { readFile } from "node:fs/promises";
import { parseHTML } from "linkedom";

const source = (
  await build({
    entryPoints: ["src/theme/download-frames.ts"],
    bundle: true,
    write: false,
    format: "esm",
  })
).outputFiles[0].text;
const { framedDownload, installDownloadFrames } = await import(
  `data:text/javascript,${encodeURIComponent(source)}`
);
const ORIGIN = "https://nas.example:5001";

function page() {
  const { document } = parseHTML("<html><body></body></html>");
  const frames = [];
  const create = document.createElement.bind(document);
  document.createElement = (name) => {
    const element = create(name);
    if (name === "iframe") {
      const inner = parseHTML("<html><body></body></html>").document;
      Object.defineProperty(element, "contentDocument", { value: inner });
      const clicks = [];
      inner.addEventListener("click", ({ target }) =>
        clicks.push([target.href, target.download]),
      );
      frames.push(clicks);
    }
    return element;
  };
  const capture = [];
  let bubble = [];
  const host = {
    document,
    location: { origin: ORIGIN },
    addEventListener: (_, handler, useCapture) =>
      (useCapture ? capture : bubble).push(handler),
    removeEventListener: (_, handler) =>
      (bubble = bubble.filter((item) => item !== handler)),
    setTimeout: () => 0,
  };
  installDownloadFrames(host);
  const click = (attributes, defaultPrevented = false) => {
    const anchor = create("a");
    for (const [name, value] of Object.entries(attributes))
      anchor.setAttribute(name, value);
    const event = {
      target: anchor,
      defaultPrevented,
      preventDefault: () => (event.defaultPrevented = true),
    };
    for (const handler of capture) handler(event);
    for (const handler of [...bubble]) handler(event);
    return event.defaultPrevented;
  };
  return { click, frames, host };
}

test("every download of one Download all loop gets its own frame", () => {
  const { click, frames } = page();
  for (const name of ["a.png", "b.zip", "c.pdf"])
    assert.equal(
      click({ href: `${ORIGIN}/webapi/entry.cgi/${name}`, download: name }),
      true,
    );
  assert.deepEqual(
    frames,
    ["a.png", "b.zip", "c.pdf"].map((name) => [
      [`${ORIGIN}/webapi/entry.cgi/${name}`, name],
    ]),
  );
});

test("ordinary links, cancelled clicks and other origins are untouched", () => {
  const { click, frames } = page();
  assert.equal(click({ href: `${ORIGIN}/chat` }), false);
  assert.equal(click({ href: "https://evil.example/a", download: "a" }), false);
  click({ href: `${ORIGIN}/a`, download: "a" }, true);
  assert.equal(frames.length, 0);
});

test("a page listener added later can still cancel the download", () => {
  const { click, frames, host } = page();
  click({ href: `${ORIGIN}/a`, download: "a" });
  assert.equal(frames.length, 1);
  host.addEventListener("click", (event) => event.preventDefault());
  click({ href: `${ORIGIN}/b`, download: "b" });
  assert.equal(frames.length, 1);
});

test("only same-origin files and blobs are framed", () => {
  for (const href of [`${ORIGIN}/a?b=c`, `blob:${ORIGIN}/id`])
    assert.equal(framedDownload(href, ORIGIN), true, href);
  for (const href of [
    "https://nas.example/a",
    "http://nas.example:5001/a",
    "blob:https://other.example/id",
    "blob:null/id",
    "data:text/plain,a",
    "javascript:void 0",
    "",
  ])
    assert.equal(framedDownload(href, ORIGIN), false, href);
});

test("the script is injected on macOS", async () => {
  const services = await readFile("src-tauri/src/services.rs", "utf8");
  assert.match(
    services,
    /#\[cfg\(target_os = "macos"\)\]\s*\{\s*builder = builder\.initialization_script\(include_str!\("\.\.\/download-frames\.js"\)\)/,
  );
});
