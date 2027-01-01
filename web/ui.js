export const $ = id => document.getElementById(id);

export function newRequestId() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, "0")).join("");
}

const CURRENCY_SYMBOLS = {
  GBP: "£",
  EUR: "€",
  USD: "$",
  AUD: "A$",
  CAD: "C$",
};
const supportedCurrencies = new Set(Object.keys(CURRENCY_SYMBOLS));
let activeCurrency = "GBP";
let currencyFmt = new Intl.NumberFormat("en-GB", { style: "currency", currency: "GBP" });
const ukTime = new Intl.DateTimeFormat("en-GB", { dateStyle: "medium", timeStyle: "short", timeZone: "Europe/London" });
const ukDay = new Intl.DateTimeFormat("en-CA", { year: "numeric", month: "2-digit", day: "2-digit", timeZone: "Europe/London" });
const shortDate = new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "short", timeZone: "UTC" });

export function currencySymbol() {
  return CURRENCY_SYMBOLS[activeCurrency] ?? "£";
}

export function syncCurrencyLabels(root = document) {
  const sym = currencySymbol();
  for (const el of root.querySelectorAll("[data-currency-label]")) {
    el.textContent = el.dataset.currencyLabel.replaceAll("{sym}", sym);
  }
  for (const el of root.querySelectorAll("[data-currency-zero]")) {
    el.textContent = money(0);
  }
  for (const el of root.querySelectorAll("[data-currency-placeholder]")) {
    el.placeholder = el.dataset.currencyPlaceholder.replaceAll("{sym}", sym);
  }
  for (const btn of root.querySelectorAll("button.chip[data-stake]")) {
    btn.textContent = sym + btn.dataset.stake;
  }
}

export function setCurrency(code) {
  const clean = supportedCurrencies.has(code) ? code : "GBP";
  activeCurrency = clean;
  currencyFmt = new Intl.NumberFormat("en-GB", { style: "currency", currency: clean });
  if (typeof document !== "undefined") syncCurrencyLabels(document);
}

export const money = value => currencyFmt.format(value);
export const dateTime = value => ukTime.format(new Date(value));
export const number = id => $(id).value === "" ? null : $(id).valueAsNumber;

export function signedMoney(value) {
  if (value > 0) return "+" + currencyFmt.format(value);
  return currencyFmt.format(value);
}

export function amountClass(value) {
  if (value > 0) return "amount positive";
  if (value < 0) return "amount negative";
  return "amount";
}

export const providerName = value => ({
  the_odds_api: "The Odds API", oddspapi: "OddsPapi", propline: "PropLine", manual: "Manual entry",
})[value];
export const exchangeName = value => ({
  smarkets: "Smarkets", betfair_ex_uk: "Betfair Exchange", matchbook: "Matchbook",
})[value] ?? "Betfair Exchange";
export const modeName = value => ({
  qualifying: "Qualifying", freebet: "Free bet", boost: "Boosted", manual: "Manual",
})[value];

export function element(tag, text, className) {
  const item = document.createElement(tag);
  if (text != null) item.textContent = text;
  if (className) item.className = className;
  return item;
}

export function badge(text, tone = "neutral") {
  return element("span", text, "badge badge-" + tone);
}

export function button(text, action, className = "") {
  const item = element("button", text, className);
  item.type = "button";
  item.addEventListener("click", action);
  return item;
}

export function notice(id, text = "", tone = false) {
  const node = $(id);
  const kind = tone === true ? "error" : (tone || "");
  node.textContent = text;
  node.classList.toggle("error", kind === "error");
  node.classList.toggle("success", kind === "success");
  node.classList.toggle("info", kind === "info");
}

export function setCountBadge(id, total) {
  const node = $(id);
  if (!node) return;
  node.textContent = total > 0 ? String(total) : "";
  node.hidden = total <= 0;
}

export function dueBadge(isoDate) {
  if (!isoDate) return null;
  const today = ukDay.format(new Date());
  if (isoDate < today) return { text: "Overdue · " + shortDate.format(new Date(isoDate + "T00:00:00Z")), tone: "bad" };
  if (isoDate === today) return { text: "Due today", tone: "warn" };
  return { text: "Due " + shortDate.format(new Date(isoDate + "T00:00:00Z")), tone: "neutral" };
}

function fallbackCopyText(text) {
  let intercepted = false;
  const onCopy = event => {
    if (!event.clipboardData) return;
    event.clipboardData.setData("text/plain", text);
    event.preventDefault();
    intercepted = true;
  };
  const area = document.createElement("textarea");
  area.className = "copy-buffer";
  area.value = text;
  area.setAttribute("aria-hidden", "true");
  area.tabIndex = -1;
  document.body.append(area);

  const active = document.activeElement;
  const selection = document.getSelection();
  const previousRange = selection && selection.rangeCount > 0 ? selection.getRangeAt(0) : null;

  let copied = false;
  document.addEventListener("copy", onCopy, true);
  try {
    area.contentEditable = "true";
    area.readOnly = false;
    area.focus({ preventScroll: true });
    area.select();
    const range = document.createRange();
    range.selectNodeContents(area);
    if (selection) {
      selection.removeAllRanges();
      selection.addRange(range);
    }
    area.setSelectionRange(0, text.length);
    copied = document.execCommand("copy") || intercepted;
  } catch {
    copied = intercepted;
  } finally {
    document.removeEventListener("copy", onCopy, true);
  }

  area.remove();
  if (selection) {
    selection.removeAllRanges();
    if (previousRange) selection.addRange(previousRange);
  }
  if (active && typeof active.focus === "function") {
    try { active.focus({ preventScroll: true }); } catch {}
  }
  return copied;
}

export async function copyText(text, control, label = "Copy") {
  const value = String(text ?? "");
  let copied = fallbackCopyText(value);
  if (window.isSecureContext && navigator.clipboard?.writeText) {
    try {
      await navigator.clipboard.writeText(value);
      copied = true;
    } catch {
      // Keep synchronous fallback result if Clipboard API is blocked.
    }
  }
  if (control) {
    control.textContent = copied ? "Copied" : "Copy failed";
    window.clearTimeout(control._copyTimer);
    control._copyTimer = window.setTimeout(() => { control.textContent = label; }, 1400);
  }
  return copied;
}

export function options(id, choices, label, selected = "") {
  const select = $(id);
  select.replaceChildren(new Option(label, ""), ...choices.map(([value, text]) => new Option(text, value)));
  select.value = choices.some(([value]) => value === selected) ? selected : "";
}

export function bookOptions(books) {
  return books.map(row => [row.id, row.value.name]);
}

export function goodBookOptions(books) {
  return bookOptions(books.filter(row => row.value.saved_category === "good"));
}

export function bookName(workspace, id) {
  return workspace.books.find(row => row.id === id)?.value.name ?? id;
}

export function todoTitleWithBook(workspace, bookId, rawTitle) {
  const title = (rawTitle ?? "").trim();
  const book = bookId ? bookName(workspace, bookId).trim() : "";
  if (!book) return title;
  if (!title) return book;
  const norm = value => value.toLowerCase().replace(/[^a-z0-9]/g, "");
  const normBook = norm(book);
  const normTitle = norm(title);
  if (normBook && normTitle.startsWith(normBook)) return title;
  return book + " - " + title;
}

export function accountName(workspace, venue, account) {
  if (venue === "bookmaker") return bookName(workspace, account);
  return { smarkets: "Smarkets", betfair_ex_uk: "Betfair Exchange", matchbook: "Matchbook" }[account] ?? account ?? "exchange";
}

export async function api(path, method = "GET", data) {
  const headers = { "x-matched-better": "web" };
  if (data !== undefined) headers["content-type"] = "application/json";
  const response = await fetch(path, {
    method, headers, body: data === undefined ? undefined : JSON.stringify(data),
  });
  if (!response.ok) {
    if (response.status === 401 && path !== "/api/login") {
      window.dispatchEvent(new Event("session-expired"));
    }
    const body = await response.json().catch(() => null);
    throw new Error(body?.error ?? "The workspace could not complete this request.");
  }
  return response.status === 204 ? null : response.json();
}

export async function run(control, status, action) {
  if (control) control.disabled = true;
  try {
    await action();
  } catch (error) {
    notice(status, error.message, true);
  } finally {
    if (control) control.disabled = false;
  }
}

export function submit(formId, status, action) {
  $(formId).addEventListener("submit", event => {
    event.preventDefault();
    run(event.submitter, status, action);
  });
}
