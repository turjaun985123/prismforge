// Responsive proof for the PrismForge site, run by the Pages workflow
// after the WASM playground, gallery and IDE screenshot are generated.
// Serves site/ locally, drives the runner's Chrome via playwright-core,
// screenshots index/playground/docs at phone and desktop sizes, and
// asserts: viewport meta, no horizontal overflow, >=44px touch targets,
// a working hamburger menu / docs contents toggle, and that the gallery
// and the WASM renders actually paint. Screenshots land in
// $SCREENSHOT_DIR (default ./responsive-screenshots) for CI artifacts;
// they are never committed and never deployed with the site.
import { createServer } from "node:http";
import { readFile, mkdir } from "node:fs/promises";
import { createRequire } from "node:module";
import { dirname, extname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";

const SITE_DIR = dirname(fileURLToPath(import.meta.url));
const SHOT_DIR = process.env.SCREENSHOT_DIR || "responsive-screenshots";
const MIME = {
  ".html": "text/html; charset=utf-8",
  ".css": "text/css",
  ".js": "text/javascript",
  ".mjs": "text/javascript",
  ".json": "application/json",
  ".wasm": "application/wasm",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".svg": "image/svg+xml",
};

const server = createServer(async (req, res) => {
  try {
    let path = decodeURIComponent(new URL(req.url, "http://localhost").pathname);
    if (path === "/") path = "/index.html";
    const file = normalize(join(SITE_DIR, path));
    if (!file.startsWith(SITE_DIR)) throw new Error("outside site dir");
    const body = await readFile(file);
    res.writeHead(200, { "content-type": MIME[extname(file)] || "application/octet-stream" });
    res.end(body);
  } catch {
    res.writeHead(404);
    res.end("not found");
  }
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const base = `http://127.0.0.1:${server.address().port}`;

let chromium;
if (process.env.PLAYWRIGHT_CORE_DIR) {
  const require = createRequire(import.meta.url);
  ({ chromium } = require(join(process.env.PLAYWRIGHT_CORE_DIR, "node_modules", "playwright-core")));
} else {
  ({ chromium } = await import("playwright-core"));
}
const browser = await chromium.launch({
  executablePath: process.env.CHROME_PATH || undefined,
  args: ["--no-sandbox", "--disable-dev-shm-usage"],
});

const failures = [];
function check(condition, label) {
  console.log(`${condition ? "PASS" : "FAIL"} ${label}`);
  if (!condition) failures.push(label);
}

// Runs in the page: document overflow plus the elements causing it
// (descendants of intentional scroll containers are exempt).
function overflowReport() {
  const cw = document.documentElement.clientWidth;
  const bad = [];
  for (const el of document.querySelectorAll("body *")) {
    const r = el.getBoundingClientRect();
    if (!r.width || !r.height) continue;
    if (r.right <= cw + 1 && r.left >= -1) continue;
    if (el.closest("pre, .table-scroll")) continue;
    bad.push(
      `${el.tagName.toLowerCase()}${el.className && typeof el.className === "string" ? "." + el.className.split(" ").join(".") : ""}` +
        ` left=${Math.round(r.left)} right=${Math.round(r.right)} width=${Math.round(r.width)}`
    );
    if (bad.length >= 10) break;
  }
  return { scrollWidth: document.documentElement.scrollWidth, clientWidth: cw, bad };
}

// Runs in the page: visible interactive controls smaller than 44px.
function smallTargets() {
  const selector =
    "nav a, .btn, button, select, input[type=range], .filters button, .toc a";
  const small = [];
  for (const el of document.querySelectorAll(selector)) {
    const r = el.getBoundingClientRect();
    const style = getComputedStyle(el);
    if (!r.width || !r.height || style.display === "none" || style.visibility === "hidden")
      continue;
    if (r.height < 43.5 || r.width < 43.5) {
      small.push(
        `${el.tagName.toLowerCase()} "${(el.textContent || el.id || "").trim().slice(0, 24)}"` +
          ` ${Math.round(r.width)}x${Math.round(r.height)}`
      );
    }
  }
  return small;
}

function canvasPainted(id) {
  const canvas = document.getElementById(id);
  if (!canvas || !canvas.width) return false;
  const data = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data;
  let painted = 0;
  for (let i = 3; i < data.length; i += 4 * 997) if (data[i] > 0) painted++;
  return painted > 20;
}

const PAGES = [
  {
    name: "index",
    path: "/index.html",
    ready: async (page) => {
      await page.waitForFunction(
        () => document.querySelectorAll("#gallery-grid figure").length >= 100,
        null,
        { timeout: 30000 }
      );
      await page.waitForFunction(canvasPainted, "hero-art", { timeout: 30000 });
    },
    extra: async (page, label) => {
      const figures = await page.locator("#gallery-grid figure").count();
      check(figures >= 100, `${label}: gallery renders ${figures} generator examples`);
      check(await page.evaluate(canvasPainted, "hero-art"), `${label}: hero canvas painted by WASM`);
    },
  },
  {
    name: "playground",
    path: "/playground.html",
    ready: async (page) => {
      await page.waitForFunction(
        () => document.getElementById("status").textContent.startsWith("Rendered"),
        null,
        { timeout: 30000 }
      );
    },
    extra: async (page, label) => {
      check(await page.evaluate(canvasPainted, "preview"), `${label}: preview canvas painted by WASM`);
      const sliders = await page.locator("#params input[type=range]").count();
      check(sliders >= 1, `${label}: param sliders built (${sliders})`);
      const editor = await page.locator("#editor").boundingBox();
      const preview = await page.locator("#preview").boundingBox();
      check(
        Boolean(editor && preview && preview.width <= page.viewportSize().width),
        `${label}: editor and preview fit the viewport width`
      );
    },
  },
  {
    name: "docs",
    path: "/docs.html",
    ready: async (page) => {
      await page.waitForFunction(
        () => document.querySelectorAll(".table-scroll table").length >= 3,
        null,
        { timeout: 10000 }
      );
    },
    extra: async (page, label) => {
      const wrapped = await page.locator(".table-scroll table").count();
      const tables = await page.locator(".docs-body table").count();
      check(wrapped === tables && tables >= 3, `${label}: all ${tables} tables in scroll containers`);
    },
  },
];

const VIEWPORTS = [
  {
    name: "mobile",
    context: {
      viewport: { width: 390, height: 844 },
      isMobile: true,
      hasTouch: true,
      deviceScaleFactor: 1,
      userAgent:
        "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Mobile Safari/537.36",
    },
  },
  {
    name: "desktop",
    context: { viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 },
  },
];

await mkdir(SHOT_DIR, { recursive: true });

for (const viewport of VIEWPORTS) {
  const context = await browser.newContext(viewport.context);
  for (const target of PAGES) {
    const label = `${target.name} ${viewport.name} ${viewport.context.viewport.width}x${viewport.context.viewport.height}`;
    const page = await context.newPage();
    const pageErrors = [];
    page.on("pageerror", (err) => pageErrors.push(String(err)));
    page.on("console", (msg) => {
      if (msg.type() === "error") console.log(`  console error (${label}): ${msg.text()}`);
    });
    try {
      await page.goto(base + target.path, { waitUntil: "load", timeout: 60000 });
      await target.ready(page);

      const meta = await page.getAttribute('meta[name="viewport"]', "content");
      check(Boolean(meta && meta.includes("width=device-width")), `${label}: viewport meta (${meta})`);

      const overflow = await page.evaluate(overflowReport);
      check(
        overflow.scrollWidth <= overflow.clientWidth + 1 && overflow.bad.length === 0,
        `${label}: no horizontal overflow (scrollWidth=${overflow.scrollWidth} clientWidth=${overflow.clientWidth})` +
          (overflow.bad.length ? ` offenders: ${overflow.bad.join("; ")}` : "")
      );

      const small = await page.evaluate(smallTargets);
      check(small.length === 0, `${label}: touch targets >=44px` + (small.length ? ` small: ${small.join("; ")}` : ""));

      await target.extra(page, label);
      check(pageErrors.length === 0, `${label}: no page errors` + (pageErrors.length ? `: ${pageErrors.join("; ")}` : ""));

      await page.evaluate(() => window.scrollTo(0, 0));
      await page.screenshot({ path: join(SHOT_DIR, `${target.name}-${viewport.name}.png`) });

      if (viewport.name === "mobile") {
        // Hamburger opens the full nav, every link reachable at 48px.
        await page.locator(".menu-btn").click();
        const expanded = await page.getAttribute(".menu-btn", "aria-expanded");
        const linksVisible = await page.locator("#nav-links a").first().isVisible();
        check(expanded === "true" && linksVisible, `${label}: hamburger opens nav`);
        const smallOpen = await page.evaluate(smallTargets);
        check(
          smallOpen.length === 0,
          `${label}: open-menu touch targets >=44px` + (smallOpen.length ? ` small: ${smallOpen.join("; ")}` : "")
        );
        const menuOverflow = await page.evaluate(overflowReport);
        check(menuOverflow.scrollWidth <= menuOverflow.clientWidth + 1 && menuOverflow.bad.length === 0,
          `${label}: open menu causes no horizontal overflow`);
        if (target.name === "index")
          await page.screenshot({ path: join(SHOT_DIR, "index-mobile-menu.png") });
        await page.locator(".menu-btn").click();

        if (target.name === "docs") {
          await page.locator(".toc-toggle").click();
          const tocVisible = await page.locator(".toc-links a").first().isVisible();
          check(tocVisible, `${label}: contents toggle opens the guide TOC`);
          const smallToc = await page.evaluate(smallTargets);
          check(
            smallToc.length === 0,
            `${label}: open-TOC touch targets >=44px` + (smallToc.length ? ` small: ${smallToc.join("; ")}` : "")
          );
          await page.screenshot({ path: join(SHOT_DIR, "docs-mobile-toc.png") });
        }
      } else {
        const menuHidden = await page.locator(".menu-btn").isHidden();
        const linksVisible = await page.locator("#nav-links a").first().isVisible();
        check(menuHidden && linksVisible, `${label}: full nav inline, no hamburger`);
      }
    } catch (err) {
      check(false, `${label}: ${err.message.split("\n")[0]}`);
      try {
        await page.screenshot({ path: join(SHOT_DIR, `${target.name}-${viewport.name}-failure.png`) });
      } catch { /* page may already be gone */ }
    } finally {
      await page.close();
    }
  }
  await context.close();
}

await browser.close();
server.close();

if (failures.length) {
  console.error(`\nresponsive-check: ${failures.length} failure(s)`);
  for (const failure of failures) console.error(`  - ${failure}`);
  process.exit(1);
}
console.log("\nresponsive-check: all mobile + desktop checks passed");
