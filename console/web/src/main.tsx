import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { Access } from "./pages/Access";
import { Activity } from "./pages/Activity";
import { AppPage } from "./pages/AppPage";
import { Apps } from "./pages/Apps";
import { Backups } from "./pages/Backups";
import { Box } from "./pages/Box";
import { Store, StoreApp } from "./pages/Store";
import { useRoute } from "./route";
import { Shell, SignIn } from "./shell";
import { Provider } from "./state";
import "./style.css";

function Screen() {
  const { page, id } = useRoute();
  if (page === "store") return id ? <StoreApp profile={id} /> : <Store />;
  if (page === "backups") return <Backups />;
  if (page === "access") return <Access />;
  if (page === "box") return <Box />;
  if (page === "activity") return <Activity />;
  return id ? <AppPage key={id} id={Number(id)} /> : <Apps />;
}
createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Provider gate={(gate) => <SignIn gate={gate} />}>
      <Shell>
        <Screen />
      </Shell>
    </Provider>
  </StrictMode>,
);
