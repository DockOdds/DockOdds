export const $ = id => document.getElementById(id);

const pounds = new Intl.NumberFormat("en-GB", { style: "currency", currency: "GBP" });
const ukTime = new Intl.DateTimeFormat("en-GB", { dateStyle: "medium", timeStyle: "short", timeZone: "Europe/London" });

export const money = value => pounds.format(value);
export const dateTime = value => ukTime.format(new Date(value));
export const number = id => $(id).value === "" ? null : $(id).valueAsNumber;

export const providerName = value => ({
  the_odds_api: "The Odds API", oddspapi: "OddsPapi", manual: "Manual entry",
})[value];
export const exchangeName = value => value === "smarkets" ? "Smarkets" : "Betfair Exchange";
export const modeName = value => ({ qualifying: "Qualifying", freebet: "Free bet", manual: "Manual" })[value];

export function element(tag, text, className) {
  const item = document.createElement(tag);
  if (text != null) item.textContent = text;
  if (className) item.className = className;
  return item;
}

export function button(text, action, className = "") {
  const item = element("button", text, className);
  item.type = "button";
  item.addEventListener("click", action);
  return item;
}

export function notice(id, text = "", error = false) {
  $(id).textContent = text;
  $(id).classList.toggle("error", error);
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

export function accountName(workspace, venue, account) {
  if (venue === "bookmaker") return bookName(workspace, account);
  return { smarkets: "Smarkets", betfair_ex_uk: "Betfair Exchange" }[account] ?? account ?? "exchange";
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
