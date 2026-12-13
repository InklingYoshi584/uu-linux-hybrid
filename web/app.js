import { initializeAccount } from "./account.js";
import { catalogRoute, closeCatalog, showCatalog } from "./catalog.js";
import { loadDiagnostics } from "./diagnostics.js";
import { closeGame, showGame, updateGameAccess } from "./game.js";
import { refreshActivity } from "./session.js";
import { $, api } from "./ui.js";

const updateButtons = document.querySelectorAll("[data-component-update]");
const componentStatus = document.querySelectorAll("[data-component-status]");
let updating = false;

function showComponents(message, enabled) {
  for (const node of componentStatus) node.textContent = message;
  for (const button of updateButtons) button.disabled = !enabled;
}

async function refreshComponents() {
  if (updating) return;
  try {
    const state = await api("components");
    if (updating) return;
    const label = state.error ? `本地组件不可用（${state.error}）`
      : state.build ? `构建 ${state.build}` : "尚未安装官方组件";
    showComponents(state.updating ? `${label} · 正在更新` : label, state.managed);
  } catch (error) {
    if (!updating) showComponents(error.message, false);
  }
}

for (const button of updateButtons) {
  button.addEventListener("click", async () => {
    if (updating) return;
    updating = true;
    showComponents("正在检查官方组件，请稍候…", false);
    try {
      const result = await api("components", "POST");
      showComponents(
        result.changed ? `已启用构建 ${result.build}` : `构建 ${result.build} 已是当前版本`,
        true,
      );
    } catch (error) {
      showComponents(error.message, true);
    } finally {
      updating = false;
      if (location.hash === "#debug") loadDiagnostics();
    }
  });
}

const pageSections = document.querySelectorAll("[data-page]");

for (const button of document.querySelectorAll("[data-close]")) {
  button.addEventListener("click", () => document.getElementById(button.dataset.close).close());
}

function navigate() {
  const [path, query] = location.hash.slice(1).split("?");
  const [page, gameId] = path.split("/");
  const active = Array.from(pageSections).some(section => section.dataset.page === page) ? page : "overview";

  if (active !== "games") closeCatalog();
  if (active !== "game") closeGame();
  for (const section of pageSections) section.hidden = section.dataset.page !== active;
  for (const link of document.querySelectorAll("[data-nav]")) {
    if (link.dataset.nav === (active === "game" ? "games" : active)) link.setAttribute("aria-current", "page");
    else link.removeAttribute("aria-current");
  }

  if (active === "games") {
    showCatalog(new URLSearchParams(query));
  } else if (active === "game") {
    $("#back-games").href = catalogRoute;
    showGame(gameId || "");
  } else if (active === "debug") {
    loadDiagnostics();
  }
  if (active === "overview" || active === "game") refreshActivity();
  if (active === "overview" || active === "debug") refreshComponents();
  window.scrollTo(0, 0);
}

window.addEventListener("hashchange", navigate);
navigate();
initializeAccount(() => {
  updateGameAccess();
  refreshActivity();
});
