import { createContext, useContext, useState } from 'react';
import { Field } from './Field';
import { usePendingText } from './pending-edits';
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
  const [draft, setDraft] = useState('');
  const [adding, setAdding] = useState<string>();
  usePendingText(!!draft || adding !== undefined);
  const servers = new Map(catalog?.map((entry) => [entry.key, entry]));
  const keys = [
    ...new Set([...Object.keys(value), ...servers.keys(), ...(adding ? [adding] : [])]),
  ];
  const add = () => {
    if (!draft || keys.includes(draft)) return;
    setAdding(draft);
    setDraft('');
  };
  return (
    <details className="control-section">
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
            active={adding === key}
            selection={saved}
            change={(tools) => {
              if (key === adding) setAdding(undefined);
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
      {!catalog && adding === undefined && (
        <>
          <Field label="Server key">
            <input value={draft} onChange={(e) => setDraft(e.target.value)} autoComplete="off" />
          </Field>
          <button
            type="button"
            className="text-button"
            disabled={!draft || keys.includes(draft)}
            onClick={add}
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
  active,
  selection,
  change,
}: {
  name: string;
  server?: McpOption;
  missing: boolean;
  active: boolean;
  selection?: string[] | '*';
  change: (tools?: string[] | '*') => void;
}) {
  const [pending, setPending] = useState(false);
  const [custom, setCustom] = useState('');
  const selected = Array.isArray(selection) ? selection : [];
  const checked = selection !== undefined || active || pending;
  const all = selection === '*' && !pending;
  const tools = [...new Set([...(server?.tools ?? []), ...selected])];
  usePendingText(pending || !!custom);
  function commit(tools?: string[] | '*') {
    setPending(false);
    setCustom('');
    change(tools);
  }
  return (
    <section className="control-section" aria-label={`MCP server ${name}`}>
      <label>
        <input
          type="checkbox"
          checked={checked}
          onChange={(e) => (e.target.checked ? setPending(true) : commit())}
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
              onChange={(e) => (e.target.value === 'all' ? commit('*') : setPending(true))}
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
                        commit(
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
                      value={custom}
                      onChange={(e) => setCustom(e.target.value)}
                      autoComplete="off"
                    />
                  </Field>
                  <button
                    type="button"
                    className="text-button"
                    disabled={!custom || selected.includes(custom)}
                    onClick={() => commit([...selected, custom])}
                  >
                    Add tool
                  </button>
                </>
              )}
              {pending && selection === '*' && (
                <button type="button" className="text-button" onClick={() => commit('*')}>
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
