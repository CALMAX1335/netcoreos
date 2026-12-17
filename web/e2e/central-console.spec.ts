import { expect, test } from "@playwright/test";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

interface CentralState {
  owner_password: string;
  central_url: string;
  preview_port: number;
}

function centralState(): CentralState {
  return JSON.parse(
    readFileSync(fileURLToPath(new URL("./.central-state.json", import.meta.url)), "utf8"),
  );
}

test("platform console: onboard an ISP, licence it, invoice it and support it", async ({
  page,
}) => {
  const state = centralState();
  const consoleErrors: string[] = [];
  page.on("console", (message) => {
    if (message.type() === "error") consoleErrors.push(message.text());
  });
  page.on("pageerror", (error) => consoleErrors.push(String(error)));

  // Sign in through the form, pointing the console at the Central this run
  // actually started.
  await page.goto("/central.html");
  await expect(page.getByRole("heading", { name: "Sign in to Central" })).toBeVisible();
  await page.getByRole("textbox", { name: /Central address/ }).fill(state.central_url);
  await page.getByRole("textbox", { name: /^Username/ }).fill("owner");
  await page.getByLabel(/^Password/).fill(state.owner_password);
  await page.getByRole("button", { name: "Sign in" }).click();

  await expect(page.getByRole("heading", { name: "Overview", exact: true })).toBeVisible();
  await expect(page.getByText("Platform operator")).toBeVisible();

  // Onboard a business.
  await page.getByRole("navigation").getByRole("link", { name: "Businesses", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Businesses", exact: true })).toBeVisible();
  await page.getByRole("button", { name: "New business" }).click();
  await page.getByRole("textbox", { name: /^Name/ }).fill("E2E Central ISP");
  await page.getByRole("textbox", { name: /^Type/ }).fill("isp");
  await page.getByRole("textbox", { name: /^Country/ }).fill("KE");
  await page.getByRole("textbox", { name: /^Contact person/ }).fill("Central Operator");
  await page.getByRole("textbox", { name: /^Email/ }).fill("central@example.test");
  await page.getByRole("textbox", { name: /^Phone/ }).fill("254700666000");
  await page.getByRole("button", { name: "Create business" }).click();
  await expect(page.getByText("Business created: E2E Central ISP.")).toBeVisible();

  const businessRow = page.getByRole("row", { name: /E2E Central ISP/ });
  await expect(businessRow).toContainText("active");
  await businessRow.getByRole("button", { name: "open" }).click();
  await expect(page.getByRole("heading", { name: "E2E Central ISP", exact: true })).toBeVisible();
  await expect(page.getByText("No active licence. Issue one below.")).toBeVisible();

  // Define what the ISP can buy.
  await page.getByRole("navigation").getByRole("link", { name: "Plans", exact: true }).click();
  await page.getByRole("button", { name: "New plan" }).click();
  await page.getByRole("textbox", { name: /^Name/ }).fill("E2E Professional");
  await page.getByRole("combobox", { name: /^Edition/ }).selectOption("professional");
  await page.getByRole("textbox", { name: /^Monthly price/ }).fill("2500");
  await page.getByRole("textbox", { name: /^Quarterly price/ }).fill("7000");
  await page.getByRole("textbox", { name: /^Annual price/ }).fill("25000");
  await page.getByRole("spinbutton", { name: /^Routers allowed/ }).fill("2");
  await page.getByRole("spinbutton", { name: /^Admins allowed/ }).fill("3");
  await page.getByRole("spinbutton", { name: /^SMS included/ }).fill("100");
  await page.getByRole("button", { name: "Create plan" }).click();
  await expect(page.getByText(/Plan created: E2E Professional \(plan-/)).toBeVisible();
  const planRow = page.getByRole("row", { name: /E2E Professional/ });
  await expect(planRow).toContainText("professional");
  await expect(planRow).toContainText("Ksh 2,500");

  // Sign a licence and download the exact file a router verifies offline.
  await page.getByRole("navigation").getByRole("link", { name: "Licences", exact: true }).click();
  await expect(page.getByText(/^[0-9a-f]{64}$/)).toBeVisible();
  await page
    .getByRole("combobox", { name: /^Business/ })
    .selectOption({ label: "E2E Central ISP · active" });
  await page
    .getByRole("combobox", { name: /^Plan/ })
    .selectOption({ label: "E2E Professional · professional" });
  await page.getByRole("button", { name: "Issue licence" }).click();

  const licenceNotice = page.getByText(/Licence NCL-\S+ issued for professional\./);
  await expect(licenceNotice).toBeVisible();
  const licenceId = (await licenceNotice.innerText()).match(/NCL-\S+/)?.[0];
  expect(licenceId).toBeTruthy();

  const [download] = await Promise.all([
    page.waitForEvent("download"),
    page.getByRole("button", { name: "Download" }).click(),
  ]);
  const downloaded = await download.path();
  expect(downloaded).toBeTruthy();
  const signed = JSON.parse(readFileSync(downloaded!, "utf8")) as {
    claims: { business_id: string; edition: string; features: string[] };
    signature: string;
  };
  expect(signed.claims.business_id).toMatch(/^biz-/);
  expect(signed.claims.edition).toBe("professional");
  expect(signed.claims.features.length).toBeGreaterThan(0);
  expect(signed.signature).toMatch(/^[0-9a-f]{128}$/);
  await page.getByRole("button", { name: "Close", exact: true }).click();

  // Invoice the platform fee and record a manually verified payment.
  await page.getByRole("navigation").getByRole("link", { name: "Billing", exact: true }).click();
  await page.getByRole("button", { name: "New invoice" }).click();
  await page
    .getByRole("combobox", { name: /^Business/ })
    .selectOption({ label: "E2E Central ISP" });
  await page.getByRole("textbox", { name: /^Amount/ }).fill("5000");
  await page.getByRole("textbox", { name: /^Description/ }).fill("Annual platform licence");
  await page.getByRole("button", { name: "Issue invoice" }).click();

  const invoiceNotice = page.getByText(/Invoice PCI-\S+ issued\./);
  await expect(invoiceNotice).toBeVisible();
  const invoiceNumber = (await invoiceNotice.innerText()).match(/PCI-\S+/)?.[0];
  expect(invoiceNumber).toBeTruthy();

  let invoiceRow = page.getByRole("row", { name: new RegExp(invoiceNumber!) });
  await expect(invoiceRow).toContainText("issued");
  await expect(invoiceRow).toContainText("Ksh 5,000");
  await invoiceRow.getByRole("button", { name: "open" }).click();
  await expect(page.getByText(`Invoice ${invoiceNumber}`)).toBeVisible();
  await expect(page.getByRole("textbox", { name: /^Amount/ })).toHaveValue("5000");
  await page.getByRole("button", { name: "Record payment" }).click();

  const paymentNotice = page.getByText(
    /Payment PCR-\S+ recorded\. Remaining balance Ksh\s+0\./,
  );
  await expect(paymentNotice).toBeVisible();
  const receipt = (await paymentNotice.innerText()).match(/PCR-\S+/)?.[0];
  expect(receipt).toBeTruthy();

  invoiceRow = page.getByRole("row", { name: new RegExp(invoiceNumber!) });
  await expect(invoiceRow).toContainText("paid");

  // The business page now shows the licensed subscription and the invoice
  // trail that came from the server, not from local component state.
  await page.getByRole("navigation").getByRole("link", { name: "Businesses", exact: true }).click();
  await page
    .getByRole("row", { name: /E2E Central ISP/ })
    .getByRole("button", { name: "open" })
    .click();
  await expect(page.getByRole("heading", { name: "E2E Central ISP", exact: true })).toBeVisible();
  await expect(
    page.getByRole("row", { name: /E2E Professional/ }).first(),
  ).toContainText("active");
  await expect(page.getByText("professional", { exact: true }).first()).toBeVisible();

  // Support lifecycle: open a ticket, read its body, resolve it.
  await page.getByRole("navigation").getByRole("link", { name: "Support", exact: true }).click();
  await page
    .getByRole("combobox", { name: /^Business/ })
    .selectOption({ label: "E2E Central ISP" });
  await page.getByRole("textbox", { name: /^Subject/ }).fill("Router offline in Nakuru");
  await page
    .getByRole("textbox", { name: /^Body/ })
    .fill("The router has been unreachable since 08:10. Power is confirmed on site.");
  await page.getByRole("button", { name: "Open ticket" }).click();
  await expect(page.getByRole("heading", { name: "Router offline in Nakuru" })).toBeVisible();
  await expect(page.getByText(/The router has been unreachable since 08:10/)).toBeVisible();
  await page.getByRole("combobox", { name: /^Ticket status/ }).selectOption("resolved");
  await expect(page.getByText("Ticket set to resolved.")).toBeVisible();
  await expect(
    page.getByRole("row", { name: /Router offline in Nakuru/ }),
  ).toContainText("resolved");

  // Business accounts are created on Central, not on the router.
  await page.getByRole("navigation").getByRole("link", { name: "Users", exact: true }).click();
  await page.getByRole("textbox", { name: /^Username/ }).fill("e2e-central-admin");
  await page.getByLabel(/^Password/).fill("E2E-Central-User-2026");
  await page.getByRole("combobox", { name: /^Role/ }).selectOption("business_admin");
  await page
    .getByRole("combobox", { name: /^Business/ })
    .selectOption({ label: "E2E Central ISP" });
  await page.getByRole("button", { name: "Create user" }).click();
  await expect(page.getByText("User e2e-central-admin created with role business_admin.")).toBeVisible();
  await expect(
    page.getByRole("row", { name: /e2e-central-admin/ }),
  ).toContainText("business admin");

  // Settings survive a full page reload.
  await page.getByRole("navigation").getByRole("link", { name: "Settings", exact: true }).click();
  // Wait for the mount-time fetch before typing: its response must no longer
  // be able to race the draft inputs.
  await expect(page.getByRole("row", { name: /platform_currency/ })).toBeVisible();
  await page.getByRole("textbox", { name: /^Key/ }).fill("support_email");
  await page.getByRole("textbox", { name: /^Value/ }).fill("support@netcore.test");
  await page.getByRole("button", { name: "Add to draft" }).click();
  await page.getByRole("button", { name: "Save 1 change(s)" }).click();
  await expect(page.getByText("1 setting(s) saved.")).toBeVisible();
  await page.reload();
  await expect(page.getByRole("heading", { name: "Settings", exact: true })).toBeVisible();
  await expect(
    page.getByRole("row", { name: /support_email/ }).getByRole("textbox"),
  ).toHaveValue("support@netcore.test");

  // Audit records the actions this run performed.
  await page.getByRole("navigation").getByRole("link", { name: "Audit", exact: true }).click();
  await page.getByRole("textbox", { name: /Filter by exact action/ }).fill("license.issued");
  await expect(page.getByRole("row", { name: /license\.issued/ })).toBeVisible();
  await page
    .getByRole("textbox", { name: /Filter by exact action/ })
    .fill("invoice.payment_recorded");
  await expect(page.getByRole("row", { name: /invoice\.payment_recorded/ })).toBeVisible();

  // The payment ledger and the empty router registry are both real.
  await page.getByRole("navigation").getByRole("link", { name: "Payments", exact: true }).click();
  await expect(page.getByRole("cell", { name: receipt! })).toBeVisible();
  await page.getByRole("navigation").getByRole("link", { name: "Routers", exact: true }).click();
  await expect(page.getByText("No router has registered yet.")).toBeVisible();

  expect(consoleErrors).toEqual([]);
});
