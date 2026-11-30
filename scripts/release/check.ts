// 远端只有 GitHub 的读取；临时包检查后删除，公开证据追加到本机账本。
import { ledgerSummary } from "./ledger.ts";
import { checkRelease } from "./publish.ts";

if (import.meta.main) {
  try {
    if (process.argv.length !== 2)
      throw new Error(
        "用法：bun run release:check；查看已有记录用 release:ledger。",
      );
    const prepared = await checkRelease();
    try {
      console.log(ledgerSummary(prepared.ledger));
      console.log(`版本回执：${prepared.receiptPath}`);
    } finally {
      prepared.close();
    }
  } catch (error) {
    console.error(
      error instanceof Error ? error.message : "RELEASE_CHECK_FAILED",
    );
    process.exitCode = 1;
  }
}
