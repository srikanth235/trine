import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { Activity } from "./pages/Activity";
import { Agents } from "./pages/Agents";
import { AppPage } from "./pages/AppPage";
import { Catalog, CatalogApp } from "./pages/Catalog";
import { ChangePage } from "./pages/ChangePage";
import { Enter } from "./pages/Enter";
import { Home } from "./pages/Home";
import { useRoute } from "./route";
import { Shell } from "./shell";
import { Provider } from "./state";
import "./style.css";

function Page() {
  const [page, name] = useRoute();
  if (!page || page === "set-up") return <Home />;
  if (page === "apps" && name) return <AppPage key={name} name={name} />;
  if (page === "changes" && Number(name) > 0) return <ChangePage key={name} id={Number(name)} />;
  if (page === "activity") return <Activity key={name} app={name} />;
  if (page === "agents") return <Agents />;
  if (page === "catalog") return name ? <CatalogApp key={name} name={name} /> : <Catalog />;
  return (
    <section className="title">
      <div>
        <h1>There’s nothing here</h1>
        <p>
          <a href="/">Go to the start</a>
        </p>
      </div>
    </section>
  );
}
createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Provider gate={(gate) => <Enter gate={gate} />}>
      <Shell>
        <Page />
      </Shell>
    </Provider>
  </StrictMode>,
);
