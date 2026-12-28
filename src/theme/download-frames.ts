// ChatPlus's "Download all" clicks one temporary <a download> per file in a
// single loop. Each click starts a navigation of the page's main frame, and
// WebKit drops a pending navigation when the next one starts, so only the last
// file was saved. Repeating each click inside its own hidden frame gives every
// download a separate navigation that nothing else can replace.

// WebKit takes the transfer over within moments; the frame only has to outlive that.
const FRAME_LIFETIME_MS = 60_000;

/**
 * Only same-origin files and blobs: WebKit ignores `download` on other origins,
 * so those must keep going through the app's external-link checks.
 */
export const framedDownload = (href: string, origin: string) => {
  try {
    const url = new URL(href);
    return /^(https?|blob):$/.test(url.protocol) && url.origin === origin;
  } catch {
    return false;
  }
};

export function installDownloadFrames(host: Window) {
  const { document } = host;
  const repeatInFrame = (event: Event) => {
    if (event.defaultPrevented) return;
    const anchor = (event.target as Element | null)?.closest?.(
      "a[download][href]",
    ) as HTMLAnchorElement | null | undefined;
    if (!anchor || !framedDownload(anchor.href, host.location.origin)) return;
    const frame = document.createElement("iframe");
    frame.hidden = true;
    (document.body ?? document.documentElement).append(frame);
    const inner = frame.contentDocument;
    if (!inner?.body) {
      // Leave the original click to WebKit rather than lose the download.
      frame.remove();
      return;
    }
    const copy = inner.createElement("a");
    copy.href = anchor.href;
    copy.download = anchor.download;
    inner.body.append(copy);
    event.preventDefault();
    copy.click();
    host.setTimeout(() => frame.remove(), FRAME_LIFETIME_MS);
  };
  // This script loads before the page's own. Re-adding the handler as each click
  // starts puts it after every page listener, so a click the page cancels is left alone.
  host.addEventListener(
    "click",
    () => {
      host.removeEventListener("click", repeatInFrame);
      host.addEventListener("click", repeatInFrame);
    },
    true,
  );
}

if (typeof window !== "undefined" && window.top === window) {
  installDownloadFrames(window);
}
