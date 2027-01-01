import { defineConfig, globalIgnores } from "eslint/config";
import globals from "globals";
import js from "@eslint/js";

export default defineConfig([
    globalIgnores(["dist/"]),
    js.configs.recommended,
    {
        languageOptions: {
            globals: { ...globals.node, ...globals.jest },
        },
    },
]);
