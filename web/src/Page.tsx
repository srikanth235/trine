import { Activity } from "./pages/Activity";
import { Agents } from "./pages/Agents";
import { AppPage } from "./pages/AppPage";
import { Backups } from "./pages/Backups";
import { Catalog, CatalogApp } from "./pages/Catalog";
import { ChangePage } from "./pages/ChangePage";
import { Home } from "./pages/Home";
import { People } from "./pages/People";
import { useRoute } from "./route";

export function Page() {
  const [page, name] = useRoute();
  if (!page || page === "set-up") return <Home />;
  if (page === "apps" && name) return <AppPage key={name} name={name} />;
  if (page === "changes" && Number(name) > 0) return <ChangePage key={name} id={Number(name)} />;
  if (page === "activity") return <Activity key={name} app={name} />;
  if (page === "agents") return <Agents />;
  if (page === "people") return <People />;
  if (page === "backups") return <Backups />;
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
