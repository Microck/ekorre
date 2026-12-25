/**
 * Code colors for both modes, in the hues of the site. The bundled themes are built for white or blue
 * gray surfaces and lose contrast on parchment. `pnpm check:contrast` checks every color below.
 */
type CodeScope =
  | 'text'
  | 'comment'
  | 'keyword'
  | 'string'
  | 'function'
  | 'number'
  | 'type'
  | 'property'
  | 'punctuation';

export const codeColors: Record<'light' | 'dark', Record<CodeScope, string>> = {
  light: {
    text: '#2f1f17',
    comment: '#6f5a4c',
    keyword: '#a02c1f',
    string: '#476018',
    function: '#7a4627',
    number: '#785000',
    type: '#1d6266',
    property: '#6a3f52',
    punctuation: '#69503f',
  },
  dark: {
    text: '#f6ece6',
    comment: '#b79f92',
    keyword: '#f8907c',
    string: '#b9cf8a',
    function: '#eaaa86',
    number: '#f8c970',
    type: '#8fc9c6',
    property: '#e3bccb',
    punctuation: '#cfbdb1',
  },
};

function codeTheme(appearance: 'light' | 'dark') {
  const colors = codeColors[appearance];

  return {
    id: `ekorre-${appearance}`,
    name: `Ekorre ${appearance}`,
    appearance,
    style: {
      text: colors.text,
      syntax: {
        attribute: colors.property,
        boolean: colors.number,
        comment: { color: colors.comment, font_style: 'italic' },
        constant: colors.number,
        constructor: colors.type,
        function: colors.function,
        keyword: colors.keyword,
        label: colors.function,
        module: colors.type,
        namespace: colors.type,
        number: colors.number,
        operator: colors.punctuation,
        property: colors.property,
        punctuation: colors.punctuation,
        selector: colors.function,
        string: colors.string,
        'string.escape': colors.number,
        tag: colors.keyword,
        title: { color: colors.function, font_weight: 700 },
        type: colors.type,
        variable: colors.text,
        'variable.parameter': colors.property,
        variant: colors.type,
      },
    },
  };
}

export const codeThemes = { light: codeTheme('light'), dark: codeTheme('dark') };
