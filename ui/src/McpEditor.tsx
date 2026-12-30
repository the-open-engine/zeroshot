import { createContext, useContext, useState } from 'react';
import { Field } from './Field';
import { useMcpDraft } from './inspector-drafts';
import type { McpOption, Selection } from './mcp';

export const McpCatalog = createContext<readonly McpOption[] | undefined>(undefined);

/** A new or narrowed selection stays a draft until at least one tool is chosen. */
export function McpEditor({
  value,
  onChange,
}: {
  value: Selection;
  onChange: (selection: Selection) => void;
}) {
  const catalog = useContext(McpCatalog);
  const { draft, update } = useMcpDraft();
  const [startOpen] = useState(!!draft.key || draft.rows.size > 0);
  const servers = new Map(catalog?.map((entry) => [entry.key, entry]));
  const keys = [...new Set([...Object.keys(value), ...servers.keys(), ...draft.rows.keys()])];
  function editRow(key: string, custom?: string, input = draft.key) {
    const rows = new Map(draft.rows);
    const base = Object.hasOwn(value, key) ? value[key] : undefined;
    if (custom === undefined || (!custom && Array.isArray(base))) rows.delete(key);
    else rows.set(key, { custom, base });
    update({ key: input, rows });
  }
  const adding = keys.some((key) => !Object.hasOwn(value, key));
  return (
    <details className="control-section" open={startOpen}>
      <summary>MCP servers ({Object.keys(value).length})</summary>
      {keys.map((key) => {
        const server = servers.get(key);
        const saved = Object.hasOwn(value, key) ? value[key] : undefined;
        return (
          <ServerRow
            key={key}
            name={key}
            server={server}
            missing={!!catalog && !server}
            custom={draft.rows.get(key)?.custom}
            edit={(custom) => editRow(key, custom)}
            selection={saved}
            change={(tools) => {
              editRow(key);
              if (tools !== undefined) onChange({ ...value, [key]: tools });
              else {
                const next = { ...value };
                delete next[key];
                onChange(next);
              }
            }}
          />
        );
      })}
      {!catalog && !adding && (
        <>
          <Field label="Server key">
            <input
              value={draft.key}
              onChange={(e) => update({ ...draft, key: e.target.value })}
              autoComplete="off"
            />
          </Field>
          <button
            type="button"
            className="text-button"
            disabled={!draft.key || keys.includes(draft.key)}
            onClick={() => editRow(draft.key, '', '')}
          >
            Add server
          </button>
        </>
      )}
      {catalog && !keys.length && (
        <p className="helper">No MCP servers are available in this workspace.</p>
      )}
    </details>
  );
}

function ServerRow({
  name,
  server,
  missing,
  custom,
  edit,
  selection,
  change,
}: {
  name: string;
  server?: McpOption;
  missing: boolean;
  custom?: string;
  edit: (custom: string) => void;
  selection?: string[] | '*';
  change: (tools?: string[] | '*') => void;
}) {
  const pending = custom !== undefined;
  const selected = Array.isArray(selection) ? selection : [];
  const checked = selection !== undefined || pending;
  const all = selection === '*' && !pending;
  const tools = [...new Set([...(server?.tools ?? []), ...selected])];
  return (
    <section className="control-section" aria-label={`MCP server ${name}`}>
      <label>
        <input
          type="checkbox"
          checked={checked}
          onChange={(e) => (e.target.checked ? edit('') : change())}
        />{' '}
        {name}
        {missing && ' (unavailable)'}
      </label>
      <small className="helper">
        {server?.source
          ? server.source === 'org'
            ? 'Org'
            : 'Personal'
          : 'Connection determined at launch'}
        {server?.account && (server.account === 'shared' ? ' · Shared account' : ' · Your account')}
      </small>
      {checked && (
        <>
          <Field label={`Tools for ${name}`}>
            <select
              value={all ? 'all' : 'selected'}
              onChange={(e) => (e.target.value === 'all' ? change('*') : edit(''))}
            >
              <option value="selected">Selected tools</option>
              <option value="all">All tools</option>
            </select>
          </Field>
          {all ? (
            <p className="helper">Includes tools added in the future.</p>
          ) : (
            <>
              {!selected.length && (
                <p className="helper">Choose at least one tool or remove the server.</p>
              )}
              {tools.map((tool) => (
                <div key={tool}>
                  <label>
                    <input
                      type="checkbox"
                      checked={selected.includes(tool)}
                      disabled={selected.length === 1 && selected[0] === tool}
                      onChange={(e) =>
                        change(
                          e.target.checked
                            ? [...selected, tool]
                            : selected.filter((name) => name !== tool)
                        )
                      }
                    />
                    {tool}
                    {server?.tools && !server.tools.includes(tool) && ' (unavailable)'}
                  </label>
                </div>
              ))}
              {!server?.tools && (
                <>
                  <Field label={`Tool name for ${name}`}>
                    <input
                      value={custom ?? ''}
                      onChange={(e) => edit(e.target.value)}
                      autoComplete="off"
                    />
                  </Field>
                  <button
                    type="button"
                    className="text-button"
                    disabled={!custom || selected.includes(custom)}
                    onClick={() => custom && change([...selected, custom])}
                  >
                    Add tool
                  </button>
                </>
              )}
              {pending && selection === '*' && (
                <button type="button" className="text-button" onClick={() => change('*')}>
                  Cancel selection
                </button>
              )}
            </>
          )}
        </>
      )}
    </section>
  );
}
