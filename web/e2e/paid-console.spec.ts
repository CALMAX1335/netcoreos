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

test("paid console: sell, invoice, collect and activate a subscriber", async ({ page }) => {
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

  // Sell a service package, the other paid Billing write path.
  await page.getByRole("button", { name: "Add package" }).click();
  await expect(page.getByRole("heading", { name: "Add a package" })).toBeVisible();
  await page.getByRole("textbox", { name: "Name" }).fill("E2E Home 10M");
  await page.getByRole("combobox", { name: "Kind" }).selectOption("pppoe");
  await page.getByRole("spinbutton", { name: "Price (cents)" }).fill("250000");
  await page.getByRole("button", { name: "Create package" }).click();
  await expect(page.getByText(/Package E2E Home 10M created/)).toBeVisible();

  const packageRow = page.getByRole("row", { name: /E2E Home 10M/ });
  await expect(packageRow).toContainText("pppoe");
  await expect(packageRow).toContainText("Ksh 2,500");

  await page.reload();
  await expect(page.getByRole("heading", { name: "Billing" })).toBeVisible();
  await expect(page.getByRole("row", { name: /E2E Home 10M/ })).toContainText("pppoe");

  // Attach the package to the customer, invoice it, pay it, and activate it.
  await page.getByRole("link", { name: "Subscribers" }).click();
  await expect(page.getByRole("heading", { name: "Subscribers" })).toBeVisible();
  await page
    .getByRole("row", { name: new RegExp(state.account_number) })
    .getByRole("button", { name: "open" })
    .click();
  await expect(
    page.getByRole("heading", { name: new RegExp(state.customer_name) }),
  ).toBeVisible();

  await page.getByRole("button", { name: "Add subscription" }).click();
  await page.getByRole("combobox", { name: "Package" }).selectOption({ index: 1 });
  await page.getByRole("button", { name: "Create subscription" }).click();
  await expect(page.getByText(/Subscription created\./)).toBeVisible();

  const subscriptionRow = page.getByRole("row", { name: /E2E Home 10M/ });
  await expect(subscriptionRow).toContainText("pending");
  await subscriptionRow.getByRole("button", { name: "Create invoice" }).click();

  const subscriptionNotice = page.getByText(
    /Invoice NC-\S+ issued\. Record the payment in Billing, then activate\./,
  );
  await expect(subscriptionNotice).toBeVisible();
  const subscriptionInvoice = (await subscriptionNotice.innerText()).match(/NC-\S+/)?.[0];
  expect(subscriptionInvoice).toBeTruthy();

  await page.getByRole("link", { name: "Billing" }).click();
  await expect(page.getByRole("heading", { name: "Billing" })).toBeVisible();
  const subscriptionInvoiceRow = page.getByRole("row", {
    name: new RegExp(subscriptionInvoice!),
  });
  await expect(subscriptionInvoiceRow).toContainText("issued");
  await subscriptionInvoiceRow.getByRole("button", { name: "record payment" }).click();
  await expect(page.getByText(`Record payment · ${subscriptionInvoice}`)).toBeVisible();
  await page
    .locator("button")
    .filter({ hasText: /^Record payment$/ })
    .click();
  await expect(page.getByText(/Payment RCP-\S+ recorded/)).toBeVisible();

  await page.getByRole("link", { name: "Subscribers" }).click();
  await page
    .getByRole("row", { name: new RegExp(state.account_number) })
    .getByRole("button", { name: "open" })
    .click();
  const activatedRow = page.getByRole("row", { name: /E2E Home 10M/ });
  await expect(activatedRow).toContainText("active");

  // The licence is visible, the adapter label is not duplicated, and a paid
  // module is listed as enabled.
  await page.getByRole("link", { name: "System" }).click();
  await expect(page.getByRole("heading", { name: "System" })).toBeVisible();
  await expect(page.getByText("professional", { exact: true }).first()).toBeVisible();
  await expect(page.locator("body")).not.toContainText("mockmock");
  await expect(page.locator("body")).toContainText("hotspot");

  expect(consoleErrors).toEqual([]);
});
