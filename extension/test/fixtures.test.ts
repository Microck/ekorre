/** The cases that `crates/ekorre-core/tests` runs too. Every case in each file must be used. */

import { describe, expect, test } from "bun:test";
import importCases from "../../fixtures/import-cases.json";
import lineCases from "../../fixtures/line-cases.json";
import templateCases from "../../fixtures/template-cases.json";
import { COUNTRIES, countryName } from "../src/shared/countries.ts";
import type { CountryCode } from "../src/shared/countries.ts";
import { parseList } from "../src/shared/import.ts";
import {
  PROVIDER_PRESETS,
  TemplateError,
  randomSessionToken,
  readProviderLine,
  resolveAccount,
  usesPassword,
  usesPort,
  usesUsername,
  validateAccount,
  validateTemplate,
} from "../src/shared/template.ts";
import type { ProviderAccount, ProviderTemplate, SessionMode } from "../src/shared/template.ts";
import type { Scheme } from "../src/shared/value.ts";

describe("import-cases.json", () => {
  test.each(importCases.map((fixture) => [fixture.input.slice(0, 60), fixture] as const))(
    "%j",
    (_name, { input, default_scheme, expected }) => {
      expect(parseList(input, default_scheme as Scheme) as unknown).toEqual(expected);
    },
  );
});

interface AccountFixture {
  session: string;
  scheme: string;
  username: string;
  password: string;
  port: number | null;
  country: string;
}

function account(template: ProviderTemplate, fixture: AccountFixture): ProviderAccount {
  return {
    template,
    scheme: fixture.scheme as Scheme,
    username: fixture.username,
    password: fixture.password,
    port: fixture.port,
    countries: [fixture.country as CountryCode],
    session: fixture.session as SessionMode,
  };
}

function codeOf(action: () => void): string {
  try {
    action();
  } catch (error) {
    if (error instanceof TemplateError) {
      return error.code;
    }
    throw error;
  }
  return "accepted";
}

describe("template-cases.json", () => {
  const presetCases = templateCases.presets.map((fixture) => ({
    ...fixture,
    template: PROVIDER_PRESETS.find((preset) => preset.id === fixture.preset),
  }));
  test.each([...presetCases, ...templateCases.custom])("expands %#", (fixture) => {
    const source = account(fixture.template as ProviderTemplate, fixture);
    validateAccount(source);
    const proxy = resolveAccount(source, fixture.country as CountryCode, fixture.token);
    expect(proxy).toEqual({ scheme: fixture.scheme as Scheme, ...fixture.expected });
  });

  test.each(templateCases.unresolvable)("cannot resolve %#: $error", (fixture) => {
    const source = account(fixture.template as ProviderTemplate, fixture);
    expect(codeOf(() => validateAccount(source))).toBe(fixture.error);
  });

  test.each(templateCases.invalid)("refuses %#: $error", (fixture) => {
    expect(codeOf(() => validateTemplate(fixture.template as ProviderTemplate))).toBe(fixture.error);
  });

  test("has a case for each form of each preset", () => {
    for (const preset of PROVIDER_PRESETS) {
      validateTemplate(preset);
      const sessions = templateCases.presets
        .filter((fixture) => fixture.preset === preset.id)
        .map((fixture) => fixture.session);
      expect(new Set(sessions)).toEqual(new Set(["rotating", "sticky"]));
    }
  });
});

test("a template says which fields an account must fill", () => {
  const uses = (template: ProviderTemplate) => [
    usesUsername(template),
    usesPassword(template),
    usesPort(template),
  ];
  const preset = PROVIDER_PRESETS[0] as ProviderTemplate;
  expect(uses(preset)).toEqual([true, true, false]);

  // One use anywhere is enough: in either form, and in the endpoint of a single scheme.
  const rotating = { endpoint: "{country}.gate.example.com:8000", username: "", password: "" };
  expect(uses({ ...preset, rotating })).toEqual([true, true, false]);
  expect(uses({ ...preset, rotating, sticky: null })).toEqual([false, false, false]);
  const scheme_endpoints = { socks5: "{country}.gate.example.com:{port}" };
  expect(uses({ ...preset, rotating: { ...rotating, scheme_endpoints }, sticky: null })).toEqual([
    false,
    false,
    true,
  ]);
  // A text that cannot be read counts as one without placeholders, and the others still count.
  const broken = { ...rotating, username: "{username}{", password: "{password}" };
  expect(uses({ ...preset, rotating: broken, sticky: null })).toEqual([false, true, false]);
});

test("the countries and their names are those of ekorre-core", async () => {
  const source = await Bun.file(
    new URL("../../crates/ekorre-core/src/country.rs", import.meta.url),
  ).text();
  const rust = [...source.matchAll(/\(\*b"([A-Z]{2})", "([^"]+)"\)/g)].map(([, code, name]) => [
    code,
    name,
  ]);
  expect(rust.length).toBeGreaterThan(200);
  expect(COUNTRIES.map((code) => [code, countryName(code)])).toEqual(rust as Array<[CountryCode, string]>);
});

test("session tokens are eight digits and differ", () => {
  const tokens = Array.from({ length: 50 }, randomSessionToken);
  expect(tokens.every((token) => /^\d{8}$/.test(token))).toBe(true);
  expect(new Set(tokens).size).toBeGreaterThan(1);
});

describe("line-cases.json", () => {
  test.each(lineCases.map((fixture) => [`${fixture.username} at ${fixture.host}:${fixture.port}`, fixture] as const))(
    "%s",
    (_name, { scheme, host, port, username, named, country, expected }) => {
      const credentials = username === null ? null : { username, password: "s3cret" };
      const proxy = { scheme: scheme as Scheme, host, port, credentials };
      const line = readProviderLine(proxy);
      expect<string | null>(line?.country ?? null).toBe(named);
      expect(line?.ask(country as CountryCode) ?? null).toEqual(
        expected === null ? null : { ...proxy, credentials: { username: expected, password: "s3cret" } },
      );
    },
  );
});
