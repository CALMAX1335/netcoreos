import { expect, test } from "@playwright/test";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

interface StackState {
  agent_password: string;
  customer_name: string;
  customer_id: string;
  account_number: string;
  edition: string;
  agent_port: number;
  preview_port: number;
}

// Written by e2e/stack.mjs after Central signs a licence, the agent verifies
// it, and one customer exists. Read lazily so a stack startup failure reports
// its own error instead of a missing-file error during test collection.
function stackState(): StackState {
  return JSON.parse(
    readFileSync(fileURLToPath(new URL("./.state.json", import.meta.url)), "utf8"),
  );
}

test("paid console: invoice, payment, ledger and licence survive reload", async ({ page }) => {
  const state = stackState();
  const consoleErrors: string[] = [];
  page.on("console", (message) => {
    if (message.type() === "error") consoleErrors.push(message.text());
  });
  page.on("pageerror", (error) => consoleErrors.push(String(error)));

  await page.goto("/");
  await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
  await page.getByLabel(/username/i).fill("admin");
  await page.getByLabel(/password/i).fill(state.agent_password);
  await page.getByRole("button", { name: "Sign in" }).click();

  await expect(page.getByRole("heading", { name: "Overview" })).toBeVisible();
  await expect(page.getByText("professional", { exact: true }).first()).toBeVisible();

  await page.getByRole("link", { name: "Billing" }).click();
  await expect(page.getByRole("heading", { name: "Billing" })).toBeVisible();

  // Issue an invoice through the same form an operator uses.
  await page.getByRole("button", { name: "New invoice" }).click();
  await page.getByRole("combobox", { name: "Customer" }).selectOption({
    label: `${state.account_number} · ${state.customer_name}`,
  });
  await page.getByRole("textbox", { name: "Description" }).fill("E2E monthly service");
  await page.getByRole("spinbutton", { name: "Unit price (cents)" }).fill("500000");
  await page.getByRole("button", { name: "Issue invoice" }).click();

  const issueToast = page.getByText(/Invoice NC-\S+ issued/);
  await expect(issueToast).toBeVisible();
  const number = (await issueToast.innerText()).match(/NC-\S+/)?.[0];
  expect(number).toBeTruthy();

  const invoiceRow = page.getByRole("row", { name: new RegExp(number!) });
  await expect(invoiceRow).toContainText("issued");
  await expect(invoiceRow).toContainText("Ksh 5,000");
  await expect(page.getByText("Outstanding", { exact: true }).locator("..")).toContainText(
    "Ksh 5,000",
  );

  // Record a cash payment for the full balance.
  await invoiceRow.getByRole("button", { name: "record payment" }).click();
  await expect(page.getByText(`Record payment · ${number}`)).toBeVisible();
  await expect(page.getByRole("spinbutton", { name: /amount \(cents\)/i })).toHaveValue("500000");
  await page
    .locator("button")
    .filter({ hasText: /^Record payment$/ })
    .click();

  const payToast = page.getByText(/Payment RCP-\S+ recorded\. Remaining balance Ksh\s+0\./);
  await expect(payToast).toBeVisible();
  const receipt = (await payToast.innerText()).match(/RCP-\S+/)?.[0];
  expect(receipt).toBeTruthy();

  await expect(invoiceRow).toContainText("paid");
  await expect(page.getByRole("row", { name: new RegExp(receipt!) })).toContainText("Ksh 5,000");
  await expect(page.getByText("Outstanding", { exact: true }).locator("..")).toContainText(
    "Ksh 0",
  );
  await expect(page.getByText("Today", { exact: true }).locator("..")).toContainText(
    "Ksh 5,000",
  );

  // Reload: the ledger must come from the agent, not from client state.
  await page.reload();
  await expect(page.getByRole("heading", { name: "Billing" })).toBeVisible();
  await expect(page.getByRole("row", { name: new RegExp(number!) })).toContainText("paid");
  await expect(page.getByRole("row", { name: new RegExp(receipt!) })).toBeVisible();

  // The licence is visible, the adapter label is not duplicated, and a paid
  // module is listed as enabled.
  await page.getByRole("link", { name: "System" }).click();
  await expect(page.getByRole("heading", { name: "System" })).toBeVisible();
  await expect(page.getByText("professional", { exact: true }).first()).toBeVisible();
  await expect(page.locator("body")).not.toContainText("mockmock");
  await expect(page.locator("body")).toContainText("hotspot");

  expect(consoleErrors).toEqual([]);
});
