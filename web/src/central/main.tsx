import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { HashRouter } from "react-router-dom";
import CentralApp from "./CentralApp";
import { CentralAuthProvider } from "./auth";
import "../styles.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <HashRouter>
      <CentralAuthProvider>
        <CentralApp />
      </CentralAuthProvider>
    </HashRouter>
  </StrictMode>,
);
