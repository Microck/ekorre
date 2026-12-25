import cloudflare from "@cloudflare/oxlint-config";
import { defineConfig } from "oxlint";

export default defineConfig({
  extends: [cloudflare],
  env: cloudflare.env,
  ignorePatterns: [...cloudflare.ignorePatterns, "dist"],
  rules: { "eslint/complexity": "error" },
  overrides: [
    {
      // Tests read JSON fixtures and the debugging protocols of two browsers, which have no types.
      files: ["test/**"],
      rules: {
        "@nkzw/no-instanceof": "off",
        "eslint/no-promise-executor-return": "off",
        "eslint/no-useless-assignment": "off",
        "quality/no-unknown-returns": "off",
        "quality/no-unsafe-dictionary-type": "off",
        "typescript/no-explicit-any": "off",
        "typescript/no-floating-promises": "off",
        "typescript/no-unsafe-argument": "off",
        "typescript/no-unsafe-assignment": "off",
        "typescript/no-unsafe-call": "off",
        "typescript/no-unsafe-member-access": "off",
        "typescript/no-unsafe-return": "off",
        "typescript/no-unsafe-type-assertion": "off",
        "unicorn/consistent-function-scoping": "off",
        "unicorn/no-useless-spread": "off",
      },
    },
  ],
});
