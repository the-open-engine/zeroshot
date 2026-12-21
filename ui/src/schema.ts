// Presentation helpers for the Rust PayloadType wire format. Admission stays in Rust.
export type Payload = { kind: string; [key: string]: any };
export const scalarKinds = ['null', 'string', 'boolean', 'integer', 'number', 'filepath'];
export const typeLabels: Record<string, string> = {
  null: 'None',
  string: 'String',
  boolean: 'Boolean',
  integer: 'Integer',
  number: 'Number',
  filepath: 'File or folder',
  record: 'Object',
  enum: 'Enum',
  array: 'Array',
};
/** The same types as an author picks them: what the value is, in everyday words. */
export const typeChoiceLabels: Record<string, string> = {
  null: 'Nothing',
  string: 'Text',
  boolean: 'Yes or no',
  integer: 'Whole number',
  number: 'Number',
  filepath: 'File or folder',
  record: 'Named fields',
  enum: 'Choice',
  array: 'List',
};
const typeWords: Record<string, [one: string, many: string]> = {
  null: ['Nothing', 'empty values'],
  string: ['Text', 'text'],
  boolean: ['Yes or no', 'yes/no values'],
  integer: ['Whole number', 'whole numbers'],
  number: ['Number', 'numbers'],
  filepath: ['File or folder', 'files or folders'],
  record: ['Object', 'objects'],
  enum: ['Option', 'options'],
  array: ['List', 'lists'],
};
const object = (v: any) => !!v && typeof v === 'object' && !Array.isArray(v);
/** A type as a reader would say it: "Text", "List of text", "Object: name, total". */
export function typePhrase(value: any): string {
  if (!object(value) || typeof value.kind !== 'string') return 'Unspecified';
  const words = (kind: unknown) =>
    typeof kind === 'string' && Object.hasOwn(typeWords, kind) ? typeWords[kind] : undefined;
  if (value.kind === 'array') return `List of ${words(value.items?.kind)?.[1] ?? 'values'}`;
  if (value.kind === 'record') {
    const names = Object.keys(recordFields(value) ?? {});
    if (!names.length) return 'Object';
    return `Object: ${names.slice(0, 4).join(', ')}${names.length > 4 ? `, +${names.length - 4}` : ''}`;
  }
  return words(value.kind)?.[0] ?? 'Advanced';
}
/** A value by the names it carries: "task, notes". The card on the canvas has room for no more. */
export function fieldNames(value: any): string {
  const names = Object.keys(recordFields(value) ?? {});
  return names.length ? names.join(', ') : typePhrase(value).toLowerCase();
}
export function flatType(value: any): boolean {
  if (!object(value)) return false;
  if (scalarKinds.includes(value.kind)) return Object.keys(value).every((k) => k === 'kind');
  if (value.kind === 'enum')
    return (
      Object.keys(value).every((k) => ['kind', 'values'].includes(k)) &&
      Array.isArray(value.values) &&
      value.values.every((v: unknown) => typeof v === 'string')
    );
  if (value.kind === 'array')
    return (
      Object.keys(value).every((k) => ['kind', 'items'].includes(k)) &&
      object(value.items) &&
      scalarKinds.includes(value.items.kind) &&
      flatType(value.items)
    );
  return false;
}
// Record items expose field paths that native map bindings can select. Limit
// visual nesting to one item object; deeper imported types stay lossless.
export function editableFieldType(value: any, allowObjectItems = true): boolean {
  return (
    flatType(value) ||
    (allowObjectItems &&
      object(value) &&
      value.kind === 'array' &&
      Object.keys(value).every((key) => ['kind', 'items'].includes(key)) &&
      !!recordFields(value.items))
  );
}
export function recordFields(value: any): Record<string, any> | undefined {
  return object(value) && value.kind === 'record' && object(value.fields)
    ? value.fields
    : undefined;
}
export function freshType(kind: string): Payload {
  if (kind === 'record') return { kind, fields: {} };
  if (kind === 'enum') return { kind, values: ['value'] };
  if (kind === 'array') return { kind, items: { kind: 'string' } };
  return { kind };
}
export function renameField(schema: Payload, before: string, after: string): Payload {
  if (!/^[A-Za-z_][A-Za-z0-9_.-]*$/.test(after) || after.length > 128)
    throw new Error(
      'Use a letter or underscore, then up to 127 letters, numbers, dots, dashes or underscores.'
    );
  const fields = recordFields(schema);
  if (!fields || !Object.hasOwn(fields, before)) throw new Error('This field no longer exists.');
  if (after !== before && Object.hasOwn(fields, after))
    throw new Error('A field with this name already exists.');
  return {
    ...schema,
    fields: Object.fromEntries(
      Object.entries(fields).map(([name, field]) => [name === before ? after : name, field])
    ),
  };
}
export function addField(schema: Payload): Payload {
  const fields = recordFields(schema);
  if (!fields) throw new Error('Select Object to add fields.');
  let name = 'field',
    suffix = 2;
  while (Object.hasOwn(fields, name)) name = `field_${suffix++}`;
  return { ...schema, fields: { ...fields, [name]: { type: { kind: 'string' }, required: true } } };
}
export function fieldUpdate(schema: Payload, name: string, patch: Record<string, any>): Payload {
  const fields = recordFields(schema);
  if (!fields || !Object.hasOwn(fields, name)) throw new Error('This field no longer exists.');
  return { ...schema, fields: { ...fields, [name]: { ...fields[name], ...patch } } };
}
export function removeField(schema: Payload, name: string): Payload {
  return {
    ...schema,
    fields: Object.fromEntries(
      Object.entries(recordFields(schema) ?? {}).filter(([key]) => key !== name)
    ),
  };
}
export function typeSummary(value: any): string {
  if (!object(value) || typeof value.kind !== 'string') return 'Unspecified';
  if (value.kind === 'record') {
    const fields = recordFields(value);
    if (!fields) return 'Object';
    const entries = Object.entries(fields);
    if (!entries.length) return 'Empty object';
    return (
      entries
        .slice(0, 4)
        .map(([name, f]) => `${name}${f?.required === false ? '?' : ''}: ${shortType(f?.type)}`)
        .join(', ') + (entries.length > 4 ? `, +${entries.length - 4}` : '')
    );
  }
  return shortType(value);
}
function shortType(value: any): string {
  if (!object(value) || typeof value.kind !== 'string') return '?';
  if (value.kind === 'array') return `${safeLabel(value.items?.kind)}[]`;
  return safeLabel(value.kind);
}
function safeLabel(kind: unknown): string {
  return typeof kind === 'string' && Object.hasOwn(typeLabels, kind)
    ? typeLabels[kind].toLowerCase()
    : 'advanced';
}

/**
 * A smallest value of a type: nothing, false, zero, empty text, a short file name, the first
 * choice, an empty list, an object with only its required fields. Undefined for a type this cannot read.
 */
export function smallestValue(type: unknown): unknown {
  if (!object(type)) return undefined;
  const value = type as Payload;
  switch (value.kind) {
    case 'null':
      return null;
    case 'boolean':
      return false;
    case 'integer':
    case 'number':
      return 0;
    case 'string':
      return '';
    // A path may not be empty.
    case 'filepath':
      return 'file.txt';
    case 'enum':
      return Array.isArray(value.values) ? value.values[0] : undefined;
    case 'array':
      return [];
    case 'record': {
      const fields: Record<string, unknown> = {};
      for (const [name, field] of Object.entries(recordFields(value) ?? {}))
        if (object(field) && field.required !== false) fields[name] = smallestValue(field.type);
      return fields;
    }
    default:
      return undefined;
  }
}
