import { createApp } from "vue";
import App from "./App.vue";
import { installUiLogger } from "./logger";

const app = createApp(App);
installUiLogger(app);
app.mount("#app");
