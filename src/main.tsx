import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import TopBar from "./TopBar";
import "./styles.css";

const isTopBar = window.location.hash === "#topbar";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>{isTopBar ? <TopBar /> : <App />}</React.StrictMode>
);
