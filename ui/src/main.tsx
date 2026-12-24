import { createRoot } from "react-dom/client";
import { App } from "./App";
import { load } from "./store";
import "./styles.css";

await load();
createRoot(document.getElementById("root")!).render(<App />);
