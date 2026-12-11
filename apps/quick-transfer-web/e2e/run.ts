// 使用两个独立浏览器上下文与一次性 Rust 服务核验真实传输，不读取现有浏览器资料。
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdir, mkdtemp } from "node:fs/promises";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  type Browser,
  type BrowserContext,
  chromium,
  type Page,
} from "playwright";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const artifacts = join(root, ".artifacts", "2026-12-11-quick-transfer");
await mkdir(artifacts, { recursive: true });
const run = await mkdtemp(join(artifacts, "browser-"));
const metadata = Bun.spawn(
  ["cargo", "metadata", "--no-deps", "--format-version", "1"],
  {
    cwd: root,
    stdout: "pipe",
    stderr: "pipe",
    stdin: "ignore",
  },
);
const parsed = JSON.parse(await new Response(metadata.stdout).text()) as {
  target_directory: string;
};
assert.equal(await metadata.exited, 0);
const executable = join(
  parsed.target_directory,
  "debug",
  "examples",
  `quick-transfer-preview${process.platform === "win32" ? ".exe" : ""}`,
);
const server = Bun.spawn([executable], {
  cwd: root,
  stdin: "pipe",
  stdout: "pipe",
  stderr: "pipe",
});
const diagnostics = new Response(server.stderr).text();
let browser: Browser | undefined;
const receipts: {
  scenario: string;
  bytes: number;
  mode: string;
  digest: string;
}[] = [];

async function origin(): Promise<string> {
  let text = "";
  for await (const chunk of server.stdout) {
    text += new TextDecoder().decode(chunk);
    const match = /QUICK_PREVIEW_READY (http:\/\/127\.0\.0\.1:\d+)/.exec(text);
    if (match) return match[1];
  }
  throw new Error("QUICK_PREVIEW_NOT_READY");
}

async function setup(
  context: BrowserContext,
  relay: boolean,
  stream: boolean,
  interrupt: boolean,
  corrupt = false,
  existing = false,
) {
  await context.addInitScript(
    ({ relay, stream, interrupt, corrupt, existing }) => {
      Object.defineProperty(navigator, "clipboard", {
        value: {
          writeText: async (value: string) => {
            (window as Window & { __quickCopy?: string }).__quickCopy = value;
          },
        },
      });
      Object.defineProperty(window, "showSaveFilePicker", {
        configurable: true,
        value: stream
          ? async () => {
              const directory = await navigator.storage.getDirectory();
              const handle = await directory.getFileHandle("received.bin", {
                create: true,
              });
              if (existing) {
                const original = await handle.createWritable();
                await original.write("preserved-original");
                await original.close();
              }
              return handle;
            }
          : undefined,
      });
      if (relay)
        Object.defineProperty(window, "RTCPeerConnection", {
          value: undefined,
        });
      if (interrupt && typeof RTCDataChannel !== "undefined") {
        const original = RTCDataChannel.prototype.send as (
          data: string | Blob | ArrayBuffer | ArrayBufferView<ArrayBuffer>,
        ) => void;
        let sent = 0;
        RTCDataChannel.prototype.send = function (data) {
          original.call(this, data);
          if (++sent === 18) this.close();
        };
      }
      if (corrupt) {
        const original = crypto.subtle.encrypt.bind(crypto.subtle);
        let changed = false;
        crypto.subtle.encrypt = async (algorithm, key, source) => {
          const plain =
            source instanceof ArrayBuffer
              ? new Uint8Array(source)
              : new Uint8Array(
                  source.buffer,
                  source.byteOffset,
                  source.byteLength,
                );
          if (!changed && plain[0] === 1 && plain.length > 25) {
            changed = true;
            const altered = plain.slice();
            altered[25] ^= 1;
            return original(algorithm, key, altered);
          }
          return original(algorithm, key, source);
        };
      }
    },
    { relay, stream, interrupt, corrupt, existing },
  );
}

async function completed(page: Page) {
  await page
    .getByTestId("transfer-status")
    .filter({ hasText: "传输完成" })
    .waitFor({ timeout: 120000 });
}

async function scenario(
  base: string,
  name: string,
  bytes: number,
  relay: boolean,
  stream: boolean,
  interrupt = false,
  cancel = false,
  corrupt = false,
  existing = false,
) {
  assert(browser);
  const sender = await browser.newContext({
    locale: "zh-CN",
    acceptDownloads: true,
  });
  const receiver = await browser.newContext({
    locale: "zh-CN",
    acceptDownloads: true,
  });
  await setup(sender, relay, false, interrupt, corrupt);
  await setup(receiver, relay, stream, false, corrupt, existing);
  await receiver.route("**/v1/quick/config", async (route) => {
    if (name === "config-unavailable") {
      await route.abort("failed");
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, 800));
    await route.continue();
  });
  const host = await sender.newPage();
  const guest = await receiver.newPage();
  const failures: string[] = [];
  host.on("pageerror", (error) => failures.push(error.message));
  guest.on("pageerror", (error) => failures.push(error.message));
  const payloads: string[] = [];
  for (const page of [host, guest])
    page.on("request", (request) => {
      if (request.url().includes("/v1/quick/")) {
        assert(!request.url().includes("#"));
        payloads.push(request.postData() ?? "");
      }
    });
  try {
    await host.goto(`${base}/quick/`);
    const data = Buffer.alloc(bytes);
    for (let offset = 0; offset < data.length; offset++)
      data[offset] = (offset * 31 + 7) % 251;
    const filename = `private-${name}.bin`;
    const input = join(run, filename);
    await Bun.write(input, data);
    await host.locator('input[type="file"]').setInputFiles(input);
    await host.getByRole("button", { name: "复制链接", exact: true }).waitFor();
    await host.getByRole("button", { name: "复制链接", exact: true }).click();
    const invitation = await host.evaluate(
      () => (window as Window & { __quickCopy?: string }).__quickCopy,
    );
    assert(
      invitation && /^http:\/\/127\.0\.0\.1:\d+\/quick\/#/.test(invitation),
    );
    const secret = new URL(invitation).hash.split(".")[1];
    await guest.goto(invitation);
    await guest
      .getByRole("heading", { name: filename, exact: true })
      .waitFor({ timeout: 25000 });
    await guest
      .getByRole("button", { name: "接收并保存", exact: true })
      .waitFor();
    if (!relay && name !== "config-unavailable") {
      await host
        .getByTestId("transport-mode")
        .filter({ hasText: "WebRTC 直连" })
        .waitFor({ timeout: 15000 });
    }
    await guest.screenshot({
      path: join(run, `${name}-receive.png`),
      fullPage: true,
    });
    await guest
      .getByRole("button", { name: "接收并保存", exact: true })
      .click();
    if (corrupt || existing) {
      if (existing) {
        await guest.getByText("目标文件已有内容", { exact: false }).waitFor();
      } else {
        await guest
          .getByTestId("transfer-status")
          .filter({ hasText: "传输未完成" })
          .waitFor({ timeout: 30000 });
      }
      assert.equal(
        await guest
          .getByRole("link", { name: "保存文件", exact: true })
          .count(),
        0,
      );
      const original = await guest.evaluate(async () => {
        const directory = await navigator.storage.getDirectory();
        return (
          await (await directory.getFileHandle("received.bin")).getFile()
        ).text();
      });
      assert.equal(original, existing ? "preserved-original" : "");
      assert.deepEqual(failures, []);
      receipts.push({
        scenario: name,
        bytes: 0,
        mode: existing ? "preserved-existing" : "rejected-integrity",
        digest: createHash("sha256").update(original).digest("hex"),
      });
      return;
    }
    if (cancel) {
      await (stream ? guest : host)
        .getByRole("button", { name: "取消传输", exact: true })
        .click();
      for (const page of [host, guest]) {
        await page
          .getByTestId("transfer-status")
          .filter({ hasText: "传输已取消" })
          .waitFor({ timeout: 30000 });
      }
      assert.equal(
        await guest
          .getByRole("link", { name: "保存文件", exact: true })
          .count(),
        0,
      );
      if (stream) {
        assert.equal(
          await guest.evaluate(async () => {
            const directory = await navigator.storage.getDirectory();
            return (
              await (await directory.getFileHandle("received.bin")).getFile()
            ).size;
          }),
          0,
        );
      }
      receipts.push({
        scenario: name,
        bytes: 0,
        mode: "cancelled",
        digest: "",
      });
      return;
    }
    await Promise.all([completed(host), completed(guest)]);
    const expected = createHash("sha256").update(data).digest("hex");
    let actual: string;
    if (stream) {
      actual = await guest.evaluate(async () => {
        const root = await navigator.storage.getDirectory();
        const file = await (await root.getFileHandle("received.bin")).getFile();
        const digest = new Uint8Array(
          await crypto.subtle.digest("SHA-256", await file.arrayBuffer()),
        );
        return Array.from(digest, (value) =>
          value.toString(16).padStart(2, "0"),
        ).join("");
      });
    } else {
      const download = guest.waitForEvent("download");
      await guest.getByRole("link", { name: "保存文件", exact: true }).click();
      const result = await download;
      const output = join(run, `${name}-received.bin`);
      await result.saveAs(output);
      actual = createHash("sha256")
        .update(new Uint8Array(await Bun.file(output).arrayBuffer()))
        .digest("hex");
    }
    assert.equal(actual, expected);
    const mode = (await host.getByTestId("transport-mode").textContent()) ?? "";
    assert.equal(
      mode,
      relay || interrupt || name === "config-unavailable"
        ? "加密中转"
        : "WebRTC 直连",
    );
    assert.deepEqual(failures, []);
    assert(
      payloads.every(
        (body) => !body.includes(secret) && !body.includes(filename),
      ),
    );
    await host.screenshot({
      path: join(run, `${name}-complete.png`),
      fullPage: true,
    });
    receipts.push({ scenario: name, bytes, mode, digest: actual });
  } finally {
    await sender.close();
    await receiver.close();
  }
}

try {
  const base = await Promise.race([
    origin(),
    Bun.sleep(30000).then(() => {
      throw new Error("QUICK_PREVIEW_TIMEOUT");
    }),
  ]);
  browser = await chromium.launch({ channel: "chrome", headless: true });
  const mobile = await browser.newContext({
    viewport: { width: 390, height: 844 },
  });
  const welcome = await mobile.newPage();
  await welcome.goto(`${base}/quick/`);
  await welcome
    .getByRole("heading", { name: "网页快传", exact: true })
    .waitFor();
  assert(
    await welcome.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  );
  await welcome.screenshot({
    path: join(run, "mobile-welcome.png"),
    fullPage: true,
  });
  await welcome.evaluate(() =>
    localStorage.setItem(
      "assemble.display.v1",
      JSON.stringify({ language: "en", theme: "dark" }),
    ),
  );
  await welcome.reload();
  await welcome
    .getByRole("heading", { name: "Quick transfer", exact: true })
    .waitFor();
  assert(
    await welcome.evaluate(
      () =>
        document.documentElement.classList.contains("dark") &&
        document.documentElement.scrollWidth <= innerWidth,
    ),
  );
  await welcome.screenshot({
    path: join(run, "mobile-english-dark.png"),
    fullPage: true,
  });
  await mobile.close();
  await scenario(base, "direct", 3 * 1024 * 1024 + 13, false, false);
  await scenario(base, "relay", 2 * 1024 * 1024 + 7, true, false);
  await scenario(
    base,
    "direct-interrupted-stream",
    129 * 1024 * 1024 + 5,
    false,
    true,
    true,
  );
  await scenario(base, "empty", 0, false, false);
  await scenario(base, "cancel", 16 * 1024 * 1024, true, false, false, true);
  await scenario(
    base,
    "cancel-stream",
    16 * 1024 * 1024,
    true,
    true,
    false,
    true,
  );
  await scenario(base, "corrupt", 1024 * 1024, true, true, false, false, true);
  await scenario(base, "existing", 1024, true, true, false, false, false, true);
  await scenario(base, "config-unavailable", 1024 * 1024, false, false);
  await Bun.write(
    join(run, "receipts.json"),
    JSON.stringify({ passed: true, receipts }, null, 2),
  );
  console.log(
    JSON.stringify({
      passed: true,
      scenarios: receipts.length,
      artifacts: resolve(run),
    }),
  );
} catch (error) {
  const safe = String(error).replace(/#[\w-]{22}\.[\w-]{43}/g, "#[redacted]");
  await Bun.write(join(run, "failure.txt"), safe);
  console.error(safe);
  process.exitCode = 1;
} finally {
  await browser?.close();
  server.stdin.write("stop\n");
  server.stdin.end();
  const stopped = await Promise.race([
    server.exited.then(() => true),
    Bun.sleep(10000).then(() => false),
  ]);
  if (!stopped) server.kill();
  const messages = await diagnostics;
  if (messages) await Bun.write(join(run, "server.log"), messages);
}
