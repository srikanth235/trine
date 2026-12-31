import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { Page } from "./Page";
import { Enter } from "./pages/Enter";
import { Shell } from "./shell";
import { Provider } from "./state";
import "./style.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Provider gate={(gate) => <Enter gate={gate} />}>
      <Shell>
        <Page />
      </Shell>
    </Provider>
  </StrictMode>,
);
