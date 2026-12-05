import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type Dispatch,
  type ReactNode,
  type SetStateAction,
} from 'react';
import {
  ReactFlow,
  Background,
  Controls,
  Handle,
  Position,
  MarkerType,
  NodeToolbar,
  EdgeLabelRenderer,
  BaseEdge,
  getSmoothStepPath,
  getViewportForBounds,
  useReactFlow,
  type Node,
  type NodeProps,
  type Edge,
  type EdgeProps,
  type Viewport,
  type XYPosition,
} from '@xyflow/react';
import {
  Plus,
  Braces,
  SlidersHorizontal,
  LayoutGrid,
  ChevronDown,
  ChevronRight,
  Repeat2,
  Columns3,
  PanelRightOpen,
  Info,
  Check,
  Circle,
  LoaderCircle,
  X,
  Minus,
  FoldVertical,
  UnfoldVertical,
  Clock3,
} from 'lucide-react';
import {
  findNode,
  pathTo,
  executable,
  type Document,
  type GraphNode,
  type Positions,
  REQUEST_WORKER,
} from './domain';
import { fieldNames, typePhrase, typeSummary } from './schema';
import { callFields, type CallFields } from './profile-calls';
import { nodeOutputFields } from './node-data';
import { nodePresentation, nodeIcons } from './node-presentation';
import type { WorkerOption } from './workers';
import {
  drawableGroups,
  projectWorkflow,
  type WorkflowNode,
  type WorkflowEdge,
} from './workflow-projection';
import { compactWorkflow } from './workflow-display';
import { arrangeWorkflow } from './workflow-layout';
import {
  updateWorkflowMeasurements,
  withWorkflowDimensions,
  type WorkflowMeasurements,
} from './workflow-measurements';
import { MoreMenu } from './MoreMenu';
import {
  collapsedRunGroups,
  currentRunWork,
  revealRunWork,
  collapsedWorkflowGroups,
  revealWorkflowNode,
  type WorkflowNodeObservation,
  type WorkflowObservation,
} from './workflow-observation';
export type { WorkflowNodeObservation, WorkflowObservation } from './workflow-observation';
import { anchoredViewport, workflowGroupEntryId, workflowGroupNodeId } from './workflow-viewport';
import type { CanvasView } from './run-view-state';
import './workflow.css';

export type WorkflowAction = {
  kind: 'next' | 'outcome' | 'parallel' | 'repeat' | 'review' | 'append';
  owner: string;
};
type ActivityData = {
  item: WorkflowNode;
  document: Document;
  workers: WorkerOption[];
  action?: (a: WorkflowAction) => void;
  expand: (name: string) => void;
  readOnly: boolean;
  observation?: WorkflowNodeObservation;
  callFields?: (node: GraphNode) => CallFields | undefined;
  openCall?: (name: string) => void;
  [key: string]: unknown;
};

const observationLabels = {
  queued: 'Queued',
  idle: 'Not started',
  running: 'Running',
  suspended: 'Suspended',
  succeeded: 'Succeeded',
  failed: 'Failed',
  skipped: 'Stopped',
  recorded: 'Recorded activity',
};

function ObservationBadge({ observation }: { observation: WorkflowNodeObservation }) {
  const Icon = {
    queued: Clock3,
    idle: Circle,
    running: LoaderCircle,
    suspended: Clock3,
    succeeded: Check,
    failed: X,
    skipped: Minus,
    recorded: Clock3,
  }[observation.state];
  const showCount = (observation.count ?? 0) >= (observation.state === 'recorded' ? 1 : 2);
  const unit = observation.countUnit ?? 'execution';
  const executions = showCount
    ? `${observation.count} ${unit}${observation.count === 1 ? '' : 's'}`
    : '';
  const title = [observationLabels[observation.state], executions, observation.detail]
    .filter(Boolean)
    .join(' · ');
  return (
    <span
      className={`workflow-observation state-${observation.state}`}
      title={title}
      aria-label={title}
    >
      <Icon size={11} />
      {showCount && <span>{observation.count}</span>}
    </span>
  );
}

function ActivityToolbar({ data, selected }: { data: ActivityData; selected: boolean }) {
  const item = data.item;
  const activity = item.role === 'activity';
  const terminal = ['succeed', 'fail'].includes(item.kind);
  const groupEnd = ['join', 'map-end', 'loop-end'].includes(item.role);
  return (
    <NodeToolbar
      isVisible={
        !!selected &&
        !data.readOnly &&
        ((activity && !terminal) ||
          groupEnd ||
          ['decision', 'fork', 'loop-start', 'map-start', 'empty'].includes(item.role))
      }
      position={Position.Bottom}
      offset={8}
    >
      <div className="workflow-node-actions">
        {groupEnd && (
          <button
            aria-label={`Add next after ${item.owner}`}
            onClick={() => data.action?.({ kind: 'next', owner: item.owner })}
          >
            <Plus size={13} /> Add next
          </button>
        )}
        {activity && !terminal && (
          <>
            <button onClick={() => data.action?.({ kind: 'next', owner: item.owner })}>
              <Plus size={13} /> Add next
            </button>
            <button
              title="Run in parallel"
              aria-label={`Run ${item.owner} in parallel`}
              onClick={() => data.action?.({ kind: 'parallel', owner: item.owner })}
            >
              <Columns3 size={14} />
            </button>
            <button
              title="Repeat activity"
              aria-label={`Repeat ${item.owner}`}
              onClick={() => data.action?.({ kind: 'repeat', owner: item.owner })}
            >
              <Repeat2 size={14} />
            </button>
          </>
        )}
        {item.role === 'decision' && (
          <button onClick={() => data.action?.({ kind: 'outcome', owner: item.owner })}>
            <Plus size={13} /> Add outcome
          </button>
        )}
        {['fork', 'loop-start', 'map-start', 'empty'].includes(item.role) && (
          <button onClick={() => data.action?.({ kind: 'append', owner: item.owner })}>
            <Plus size={13} /> Add {item.role === 'fork' ? 'parallel activity' : 'activity'}
          </button>
        )}
      </div>
    </NodeToolbar>
  );
}

function Activity({ data, selected }: NodeProps<Node<ActivityData>>) {
  const { item, document, workers } = data;
  const node = findNode(document.graph.root, item.owner)!;
  const presentation = nodePresentation(document, node, workers);
  const activity = item.role === 'activity';
  const completion = item.role === 'completion';
  const Icon = activity ? presentation.Icon : (nodeIcons[item.kind] ?? presentation.Icon);
  const terminal = ['succeed', 'fail'].includes(item.kind);
  const junction = ['fork', 'join', 'loop-start', 'loop-end', 'map-end'].includes(item.role);
  const connectable = !data.readOnly && activity && !terminal;
  // A step that runs a saved profile: what it takes and returns, from the profile it names.
  const call =
    activity && node.kind === 'profile'
      ? (data.callFields?.(node) ?? callFields(document, node))
      : undefined;
  return (
    <>
      <ActivityToolbar data={data} selected={selected} />
      <div
        title={[item.label, item.detail].filter(Boolean).join(' · ')}
        aria-label={item.label}
        className={cardClass(item, { completion, junction, selected }, data.observation)}
      >
        <Handle type="target" position={Position.Left} isConnectable={connectable} />
        {data.observation && <ObservationBadge observation={data.observation} />}
        <div className="workflow-card-heading">
          <Icon size={18} />
          <span>{activity && presentation.delivery ? presentation.label : item.label}</span>
          {call && !node.body && data.openCall && (
            <ExpandButton
              owner={item.owner}
              kind="workflow-open-call"
              title="Show the steps of this saved profile"
              expand={data.openCall}
            />
          )}
        </div>
        {activity && executable(node) && (
          <ActivityDetail
            detail={presentation.detail}
            readOnly={data.readOnly}
            request={requestStanding(node, data.observation)}
          />
        )}
        {item.detail &&
          (!activity || node.kind === 'profile') &&
          !junction &&
          item.role !== 'decision' && <small title={item.detail}>{item.detail}</small>}
        {activity && executable(node) && <ActivityFields node={node} />}
        {call && <CallFieldNames fields={call} />}
        {activity && <span className="workflow-node-identity">{node.name}</span>}
        {item.role === 'collapsed' && <ExpandButton owner={item.owner} expand={data.expand} />}
        <Handle type="source" position={Position.Right} isConnectable={connectable} />
      </div>
    </>
  );
}

/** The card's classes: what part of the flow it draws, whether it is chosen, how its run went. */
function cardClass(
  item: ActivityData['item'],
  { completion, junction, selected }: { completion: boolean; junction: boolean; selected: boolean },
  observation: WorkflowNodeObservation | undefined
) {
  return [
    'workflow-card',
    completion && 'is-completion',
    junction && 'is-junction',
    `role-${item.role}`,
    `kind-${item.kind}`,
    selected && 'chosen',
    observation && `observed state-${observation.state}`,
  ]
    .filter(Boolean)
    .join(' ');
}

/** How a step's question to a person stands while the run waits for the answer. */
function requestStanding(node: GraphNode, observation: WorkflowNodeObservation | undefined) {
  return observation?.state === 'suspended' && node.worker === REQUEST_WORKER
    ? (observation.request ?? 'pending')
    : undefined;
}

/** Opens a folded group, or the steps of a saved profile, without choosing the card. */
function ExpandButton({
  owner,
  kind,
  title,
  expand,
}: {
  owner: string;
  kind?: string;
  title?: string;
  expand: (owner: string) => void;
}) {
  return (
    <button
      className={['workflow-expand', kind, 'nodrag nopan'].filter(Boolean).join(' ')}
      aria-label={`Expand ${owner}`}
      title={title}
      onClick={(e) => {
        e.stopPropagation();
        expand(owner);
      }}
    >
      Expand <ChevronRight size={13} />
    </button>
  );
}

const requestStandingLabels = {
  pending: 'Waiting for an answer',
  continued: 'Continuing',
  expired: 'Expired without an answer',
} as const;

/** The card's one-line worker detail; a suspended request step says how its question stands. */
function ActivityDetail({
  detail,
  readOnly,
  request,
}: {
  detail?: string;
  readOnly?: boolean;
  request?: keyof typeof requestStandingLabels;
}) {
  // Same one-line slot as the worker detail, so the measured layout is unchanged.
  if (request) return <small className="workflow-waiting">{requestStandingLabels[request]}</small>;
  return (
    <small className={detail ? '' : 'needs-value'}>
      {detail || (readOnly ? 'Agent' : 'Choose model')}
    </small>
  );
}

function ActivityFields({ node }: { node: GraphNode }) {
  // The card names what goes in and out; the types wait in the tooltip and the inspector.
  const outputFields = nodeOutputFields(node);
  const output = outputFields.length
    ? {
        kind: 'record',
        fields: Object.fromEntries(outputFields.map((field) => [field.name, field])),
      }
    : node.output?.kind !== 'null' && node.output?.kind
      ? node.output
      : undefined;
  return (
    <div className="workflow-fields">
      {node.input?.kind && node.input.kind !== 'null' && (
        <div title={typeSummary(node.input)}>
          <b>In</b> {fieldNames(node.input)}
        </div>
      )}
      {output && (
        <div title={typeSummary(output)}>
          <b>Out</b> {fieldNames(output)}
        </div>
      )}
    </div>
  );
}

/** The same two lines for a saved profile. An input the steps before it do not provide is marked. */
function CallFieldNames({ fields }: { fields: CallFields }) {
  const names = (list: CallFields['outputs']) =>
    list.map((field) => `${field.name}: ${typePhrase(field.type).toLowerCase()}`).join(', ');
  return (
    <div className="workflow-fields">
      {!!fields.inputs.length && (
        <div title={names(fields.inputs)}>
          <b>In</b>
          {fields.inputs.map((field, index) => (
            <span
              key={field.name}
              className={field.supplied ? undefined : 'needs-value'}
              title={field.supplied ? undefined : 'Not provided by the steps before this one'}
            >
              {index ? ', ' : ''}
              {field.name}
            </span>
          ))}
        </div>
      )}
      {!!fields.outputs.length && (
        <div title={names(fields.outputs)}>
          <b>Out</b> {fields.outputs.map((field) => field.name).join(', ')}
        </div>
      )}
    </div>
  );
}

function Region({ data }: NodeProps) {
  const value = data as any;
  return (
    <div
      className={`workflow-region region-${value.kind}`}
      style={{ width: value.width, height: value.height }}
    >
      <div className="workflow-region-header nodrag nopan">
        <button onClick={value.select}>
          <span>{value.label}</span>
        </button>
        {value.observation && <ObservationBadge observation={value.observation} />}
        <button
          title={`Collapse ${value.owner}`}
          aria-label={`Collapse ${value.owner}`}
          onClick={value.collapse}
        >
          <ChevronDown size={14} />
        </button>
      </div>
    </div>
  );
}

function FlowEdge(props: EdgeProps) {
  const data = props.data as any;
  const [normal, labelX, labelY] = getSmoothStepPath({ ...props, borderRadius: 12, offset: 22 });
  const repeat = data?.repeat;
  const lane = data?.lane ?? Math.max(props.sourceY, props.targetY) + 100;
  const path = repeat
    ? `M ${props.sourceX} ${props.sourceY} L ${props.sourceX + 26} ${props.sourceY} L ${props.sourceX + 26} ${lane} L ${props.targetX - 26} ${lane} L ${props.targetX - 26} ${props.targetY} L ${props.targetX} ${props.targetY}`
    : normal;
  return (
    <>
      <BaseEdge id={props.id} path={path} markerEnd={props.markerEnd} style={props.style} />
      {props.label && (
        <EdgeLabelRenderer>
          <button
            className={`workflow-edge-label nodrag nopan ${repeat ? 'repeat-label' : ''}`}
            style={{
              transform: `translate(-50%, -50%) translate(${repeat ? (props.sourceX + props.targetX) / 2 : labelX}px,${repeat ? lane : labelY}px)`,
            }}
            title={data?.fullLabel ?? String(props.label)}
            aria-label={`${data?.readOnly ? 'Inspect' : 'Edit'} path: ${props.label}`}
            onClick={(event) => {
              event.stopPropagation();
              data?.activate();
            }}
          >
            {String(props.label)}
          </button>
        </EdgeLabelRenderer>
      )}
    </>
  );
}
const nodeTypes = { activity: Activity, region: Region };
const edgeTypes = { workflow: FlowEdge };
const dimensions = (item: WorkflowNode) =>
  ['fork', 'join', 'loop-start', 'loop-end', 'map-end'].includes(item.role)
    ? { width: 28, height: 28 }
    : item.role === 'completion'
      ? { width: 132, height: 40 }
      : item.role === 'activity'
        ? ['succeed', 'fail'].includes(item.kind)
          ? { width: 152, height: 64 }
          : { width: 190, height: 104 }
        : item.role === 'decision'
          ? { width: 164, height: 72 }
          : { width: 190, height: 104 };

function CanvasToolbar({
  p,
  readOnly,
  selectedNode,
  collapseAll,
  expandAll,
  allCollapsed,
  noneCollapsed,
  arrange,
}: {
  p: WorkflowCanvasProps;
  readOnly: boolean;
  selectedNode: GraphNode | undefined;
  collapseAll: () => void;
  expandAll: () => void;
  allCollapsed: boolean;
  noneCollapsed: boolean;
  arrange: () => void;
}) {
  const canAddNext = selectedNode && (executable(selectedNode) || selectedNode.kind === 'profile');
  const groupTools = [
    {
      label: 'Expand all groups',
      icon: <UnfoldVertical size={17} />,
      disabled: noneCollapsed,
      onSelect: expandAll,
    },
    {
      label: 'Collapse all groups',
      icon: <FoldVertical size={17} />,
      disabled: allCollapsed,
      onSelect: collapseAll,
    },
  ];
  const tools: {
    label: string;
    title: string;
    icon: ReactNode;
    text?: string;
    onSelect: () => void;
  }[] = [
    {
      label: 'Runtime settings',
      title: 'Runtime settings · the harness and provider every agent runs on',
      icon: <SlidersHorizontal size={15} />,
      // The one tool every new profile needs, so it is named rather than left as an icon.
      text: 'Runtime',
      onSelect: () => p.runtime?.(),
    },
    {
      label: 'Graph JSON',
      title: 'Graph JSON',
      icon: <Braces size={17} />,
      onSelect: () => p.json?.(),
    },
    {
      label: 'How workflows behave',
      title: 'How workflows behave',
      icon: <Info size={17} />,
      onSelect: () => p.info?.(),
    },
    {
      label: 'Arrange workflow',
      title: 'Arrange workflow',
      icon: <LayoutGrid size={17} />,
      onSelect: arrange,
    },
  ];
  return (
    <div className="canvas-toolbar">
      <div className="canvas-start">
        {/* The view's main use leads: adding to the profile, or a host's controls. The workflow's
            own details open from the inspector button, or, while the inspector is open, from the
            empty canvas or the breadcrumb's first link. */}
        {readOnly ? (
          p.toolbarStart && <div className="canvas-host-actions">{p.toolbarStart}</div>
        ) : (
          <>
            <button
              className="button compact add-activity"
              aria-label="Add activity"
              title="Add activity"
              disabled={!!selectedNode && ['succeed', 'fail'].includes(selectedNode.kind)}
              onClick={() =>
                p.action?.({
                  kind: canAddNext
                    ? 'next'
                    : selectedNode?.kind === 'choice'
                      ? 'outcome'
                      : 'append',
                  owner:
                    selectedNode &&
                    (['seq', 'choice', 'loop', 'map', 'par'].includes(selectedNode.kind) ||
                      canAddNext)
                      ? selectedNode.name
                      : p.document.graph.root.name,
                })
              }
            >
              <Plus size={15} /> <span className="add-activity-label">Add activity</span>
            </button>
            {/* What a run is given and what it returns belong to the whole graph, which has no
                node of its own to click. */}
            <button
              className="button compact quiet-tool"
              title="What a run is given and what it returns"
              aria-current={
                p.selected === p.document.graph.root.name && !p.inspectorHidden ? 'true' : undefined
              }
              onClick={() => {
                p.select(p.document.graph.root.name);
                p.showInspector();
              }}
            >
              Run inputs and result
            </button>
            {p.toolbarStart && <div className="canvas-host-actions">{p.toolbarStart}</div>}
          </>
        )}
      </div>
      <div className="canvas-actions">
        {/* Kept in read-only views; the editor folds these into "More tools" on a phone. */}
        <div className={`canvas-group-tools ${readOnly ? '' : 'foldable'}`}>
          {groupTools.map((tool) => (
            <button
              key={tool.label}
              className="icon-button"
              title={tool.label}
              aria-label={tool.label}
              aria-disabled={tool.disabled}
              onClick={() => !tool.disabled && tool.onSelect()}
            >
              {tool.icon}
            </button>
          ))}
        </div>
        {!readOnly && (
          <>
            {/* Shown while the canvas is wide; folded behind "More tools" when it is narrow. */}
            <div className="canvas-tools">
              {tools.map((tool) => (
                <button
                  key={tool.label}
                  className={tool.text ? 'button compact quiet-tool' : 'icon-button'}
                  title={tool.title}
                  aria-label={tool.label}
                  onClick={tool.onSelect}
                >
                  {tool.icon}
                  {tool.text}
                </button>
              ))}
            </div>
            <div className="canvas-tools-more">
              <MoreMenu
                label="More tools"
                items={[
                  ...groupTools.map((tool) => ({ ...tool, className: 'canvas-group-tool' })),
                  ...tools.map(({ label, icon, onSelect }) => ({ label, icon, onSelect })),
                ]}
              />
            </div>
          </>
        )}
        {p.inspectorHidden && (
          <button
            className="icon-button"
            title="Show details"
            aria-label="Show details"
            onClick={p.showInspector}
          >
            <PanelRightOpen size={17} />
          </button>
        )}
      </div>
    </div>
  );
}

function regionBoxes(
  projection: ReturnType<typeof compactWorkflow>,
  activities: Node[],
  layoutPositions: Positions,
  currentPositions: Positions,
  layoutRegions: Record<string, { x: number; y: number; width: number; height: number }>,
  dims: Record<string, { width: number; height: number }>
) {
  return projection.regions
    .filter((r) => r.nodeIds.length)
    .map((region) => {
      const members = activities.filter((n) => region.nodeIds.includes(n.id));
      const bounds = (values: Positions) => ({
        left: Math.min(...members.map((n) => (values[n.id] ?? n.position).x)),
        top: Math.min(...members.map((n) => (values[n.id] ?? n.position).y)),
        right: Math.max(...members.map((n) => (values[n.id] ?? n.position).x + dims[n.id].width)),
        bottom: Math.max(...members.map((n) => (values[n.id] ?? n.position).y + dims[n.id].height)),
      });
      const original = bounds(layoutPositions),
        current = bounds(currentPositions),
        geometry = layoutRegions[region.id];
      const x = geometry ? geometry.x + current.left - original.left : current.left - 26;
      const y = geometry ? geometry.y + current.top - original.top : current.top - 56;
      const right = geometry
        ? geometry.x + geometry.width + current.right - original.right
        : current.right + 26;
      const bottom = geometry
        ? geometry.y + geometry.height + current.bottom - original.bottom
        : current.bottom + 26;
      return { region, x, y, width: right - x, height: bottom - y, bottom };
    })
    .filter((box) => Number.isFinite(box.x))
    .sort((a, b) => b.width * b.height - a.width * a.height);
}

function workflowEdges(
  projection: ReturnType<typeof compactWorkflow>,
  boxes: ReturnType<typeof regionBoxes>,
  activities: Node[],
  dims: Record<string, { width: number; height: number }>,
  readOnly: boolean,
  p: WorkflowCanvasProps
): Edge[] {
  const edges: Edge[] = projection.edges.map((edge, index) => ({
    ...edge,
    label: edge.shortLabel ?? edge.label,
    type: 'workflow',
    markerEnd: { type: MarkerType.ArrowClosed, width: 16, height: 16 },
    style: {
      stroke: edge.secondary
        ? 'var(--ink-muted)'
        : edge.repeat
          ? 'var(--ink-secondary)'
          : 'var(--edge)',
      strokeWidth: edge.repeat ? 1.5 : 1.2,
      strokeDasharray: edge.secondary ? '4 5' : undefined,
    },
    data: {
      ...edge,
      readOnly: readOnly || !!p.locked?.has(edge.owner ?? ''),
      lane:
        (boxes.find((b) => b.region.owner === edge.owner)?.bottom ??
          Math.max(...activities.map((n) => n.position.y + dims[n.id].height))) +
        28 +
        (index % 3) * 12,
      activate: () =>
        !readOnly &&
        !p.locked?.has(edge.owner ?? '') &&
        (edge.branchIndex !== undefined || edge.otherwise)
          ? p.editOutcome?.(edge)
          : edge.owner && p.select(edge.owner),
    },
  }));
  return edges;
}

type WorkflowCanvasProps = {
  document: Document;
  selected: string;
  positions: Positions;
  setPositions: (p: Positions) => void;
  workers: WorkerOption[];
  select: (name: string) => void;
  focus?: { name: string; tick: number };
  observation?: WorkflowObservation;
  view?: CanvasView;
  onViewChange?: (view: CanvasView) => void;
  action?: (a: WorkflowAction) => void;
  editOutcome?: (edge: WorkflowEdge) => void;
  reorder?: (source: string, target: string) => void;
  runtime?: () => void;
  json?: () => void;
  info?: () => void;
  inspectorHidden: boolean;
  showInspector: () => void;
  /** Clicking the empty canvas: selects the whole graph without opening the inspector. */
  deselect?: () => void;
  /** Controls a host places at the start of the toolbar when it has no header of its own. */
  toolbarStart?: ReactNode;
  /** Steps shown inside an opened saved profile: looked at here, never edited. */
  locked?: { has(name: string): boolean };
  /** What a step that runs a saved profile takes and returns, read from that profile. */
  callFields?: (node: GraphNode) => CallFields | undefined;
  /** Shows, or hides again, the steps of the saved profile a step runs. */
  openCall?: (name: string) => void;
  closeCall?: (name: string) => void;
};

/**
 * An activity selects its node. A group's box is drawn space, not a target of its own, so its
 * blank inside acts as the canvas (the workflow's details), except its header, whose buttons select
 * or fold the group. Double-click zoom is off on the canvas so a click always means selection; the
 * zoom controls, scroll and pinch still zoom.
 */
function clickNode(
  p: WorkflowCanvasProps,
  target: Element,
  node: { type?: string; data: unknown }
) {
  if (node.type === 'activity') p.select((node.data as ActivityData).item.owner);
  else if (node.type === 'region' && !target.closest('.workflow-region-header')) p.deselect?.();
}

/** Groups Expand and Collapse all can change: those the canvas draws, expanded or folded. */
function useDrawnGroups(document: Document) {
  return useMemo(() => drawableGroups(document), [document]);
}

export function WorkflowCanvas(p: WorkflowCanvasProps) {
  const { fitView, setCenter, setViewport } = useReactFlow();
  const fitGraph = () => void fitView({ padding: 0.12, maxZoom: 0.9, duration: 180 });
  const canvasRef = useRef<HTMLDivElement>(null);
  const readOnly = !!p.observation;
  const contextKey = p.observation?.key ?? p.document.name;
  const { collapsed, setCollapsed, initialViewport, moved } = useCanvasView(p, readOnly);
  const [error, setError] = useState('');
  const layoutRevision = useRef(0);
  const lastFocus = useRef<number | undefined>(undefined);
  const projection = useMemo(
    () => compactWorkflow(projectWorkflow(p.document, collapsed)),
    [p.document, collapsed]
  );
  const groups = useGroupToggles(projection, p.document.graph.root, setCollapsed);
  const allGroups = useDrawnGroups(p.document);
  const signature = JSON.stringify([
    projection.nodes.map((n) => [n.id, dimensions(n)]),
    projection.edges.map((e) => [e.source, e.target, e.repeat]),
    projection.regions.map((region) => [region.id, region.kind, region.nodeIds]),
  ]);
  // Manual positions belong to a particular visible topology; collapsing or wrapping
  // content must not reuse coordinates from a different arrangement of scopes.
  const layoutKey = useMemo(() => layoutKeyFor(signature), [signature]);
  const positionsRef = useRef(p.positions);
  positionsRef.current = p.positions;
  const focusRef = useRef(p.focus);
  focusRef.current = p.focus;
  const [layoutPositions, setLayoutPositions] = useState<Positions>({});
  const [layoutRegions, setLayoutRegions] = useState<
    Record<string, { x: number; y: number; width: number; height: number }>
  >({});
  const [dragPositions, setDragPositions] = useState<Positions>({});
  const [measurements, setMeasurements] = useState<WorkflowMeasurements>({});
  const [layoutBusy, setLayoutBusy] = useState(true);
  const dims = Object.fromEntries(projection.nodes.map((n) => [n.id, dimensions(n)]));
  const savedPositions = Object.fromEntries(
    projection.nodes.flatMap((node) => {
      const value = p.positions[layoutKey + node.id];
      return value ? [[node.id, value]] : [];
    })
  );
  const currentPositions = { ...layoutPositions, ...savedPositions, ...dragPositions };
  async function layout(reset = false) {
    const revision = ++layoutRevision.current;
    setLayoutBusy(true);
    try {
      const next = await arrangeWorkflow(projection, dims);
      if (revision !== layoutRevision.current) return;
      setLayoutPositions(next.positions);
      setLayoutRegions(next.regions);
      if (reset)
        p.setPositions({
          ...positionsRef.current,
          ...Object.fromEntries(
            Object.entries(next.positions).map(([id, value]) => [layoutKey + id, value])
          ),
        });
      setError('');
      const restore = initialViewport.current;
      initialViewport.current = undefined;
      const focusing = !!focusRef.current && lastFocus.current !== focusRef.current.tick;
      if (restore || reset || focusing) groups.forget();
      // A toggled group is placed by the effect on the layout state, once this layout is drawn.
      if (!groups.armed() && (restore || reset || !focusing))
        requestAnimationFrame(() =>
          requestAnimationFrame(() => {
            if (revision !== layoutRevision.current) return;
            if (restore) void setViewport(restore);
            else fitGraph();
          })
        );
    } catch (cause) {
      if (revision === layoutRevision.current) setError((cause as Error).message);
    } finally {
      if (revision === layoutRevision.current) setLayoutBusy(false);
    }
  }
  useEffect(() => {
    setCollapsed(
      p.view
        ? new Set(p.view.collapsed)
        : readOnly
          ? collapsedRunGroups(p.document.graph.root, p.observation?.nodes)
          : new Set()
    );
    setDragPositions({});
    lastFocus.current = undefined;
    groups.forget();
  }, [contextKey, readOnly]);
  // Live history arrives after the canvas mounts: unfold work as it becomes current, never refold.
  // Scrubbing and replay move through recorded work and keep the reader's folds.
  const currentWork = readOnly
    ? currentRunWork(p.document.graph.root, p.observation?.nodes).join('\n')
    : '';
  const revealedWork = useRef(p.view ? currentWork : '');
  useEffect(() => {
    if (currentWork === revealedWork.current) return;
    revealedWork.current = currentWork;
    if (currentWork && p.observation?.following)
      setCollapsed((value) => revealRunWork(value, p.document.graph.root, currentWork.split('\n')));
  }, [currentWork]);
  useEffect(() => {
    void layout();
    return () => {
      layoutRevision.current++;
    };
  }, [signature, contextKey]);
  useEffect(() => setDragPositions({}), [layoutKey]);
  useEffect(() => {
    if (!p.focus || lastFocus.current === p.focus.tick) return;
    const ancestors = pathTo(p.document.graph.root, p.focus.name)
      .slice(0, -1)
      .map((node) => node.name);
    const hidden = projection.nodes.find(
      (n) => n.role === 'collapsed' && ancestors.includes(n.owner)
    );
    if (hidden && !projection.nodes.some((n) => n.owner === p.focus!.name)) {
      setCollapsed((value) =>
        readOnly ? revealWorkflowNode(value, p.document.graph.root, p.focus!.name) : new Set()
      );
      return;
    }
    if (layoutBusy) return;
    const target = projection.nodes.find((n) => n.owner === p.focus!.name);
    if (target) {
      const position = currentPositions[target.id];
      if (position) {
        setCenter(position.x + dims[target.id].width / 2, position.y + dims[target.id].height / 2, {
          zoom: 0.95,
          duration: 220,
        });
      }
    } else {
      const region = projection.regions.find((value) => value.owner === p.focus!.name);
      const geometry = region && layoutRegions[region.id];
      if (geometry)
        setCenter(geometry.x + geometry.width / 2, geometry.y + geometry.height / 2, {
          zoom: 0.8,
          duration: 220,
        });
    }
    // Flattened sequence owners have settings but no card to center on.
    lastFocus.current = p.focus.tick;
  }, [p.focus, signature, layoutBusy]);

  const activities: Node[] = projection.nodes.map((item) =>
    withWorkflowDimensions(
      {
        id: item.id,
        type: 'activity',
        position: currentPositions[item.id] ?? { x: 0, y: 0 },
        selected: p.selected === item.owner && !p.inspectorHidden,
        data: {
          item,
          document: p.document,
          workers: p.workers,
          action: p.action,
          expand: groups.expand,
          readOnly: readOnly || !!p.locked?.has(item.owner),
          observation: p.observation?.nodes[item.owner],
          callFields: p.callFields,
          openCall: p.openCall,
        },
      },
      dimensions(item),
      measurements
    )
  );
  const boxes = regionBoxes(
    projection,
    activities,
    layoutPositions,
    currentPositions,
    layoutRegions,
    dims
  );
  const regions: Node[] = boxes.map((box, index) =>
    withWorkflowDimensions(
      {
        id: box.region.id,
        type: 'region',
        position: { x: box.x, y: box.y },
        style: { zIndex: -20 + index },
        draggable: false,
        selectable: false,
        connectable: false,
        data: {
          ...box.region,
          observation: p.observation?.nodes[box.region.owner],
          width: box.width,
          height: box.height,
          select: () => p.select(box.region.owner),
          collapse: () =>
            box.region.kind === 'profile' && p.closeCall
              ? p.closeCall(box.region.owner)
              : groups.collapse(box.region.owner),
        },
      },
      { width: box.width, height: box.height },
      measurements
    )
  );
  const edges = workflowEdges(projection, boxes, activities, dims, readOnly, p);
  const drawnNodes = [...regions, ...activities];
  groups.track(drawnNodes);
  useEffect(
    () =>
      groups.settle(() => {
        if (canvasRef.current) fitRenderedLayout(drawnNodes, canvasRef.current, setViewport);
      }),
    [layoutPositions, layoutRegions]
  );
  const selectedNode =
    p.inspectorHidden || p.locked?.has(p.selected)
      ? undefined
      : findNode(p.document.graph.root, p.selected);
  return (
    <section
      className={`canvas-region workflow-canvas ${readOnly ? 'workflow-readonly' : ''}`}
      aria-label={readOnly ? 'Run graph' : 'Workflow editor'}
    >
      <CanvasToolbar
        p={p}
        readOnly={readOnly}
        selectedNode={selectedNode}
        collapseAll={groups.collapseAll}
        expandAll={groups.expandAll}
        allCollapsed={[...allGroups].every((name) => collapsed.has(name))}
        noneCollapsed={![...allGroups].some((name) => collapsed.has(name))}
        arrange={() => void layout(true)}
      />
      <div ref={canvasRef} className={`flow ${layoutBusy ? 'workflow-arranging' : ''}`}>
        <ReactFlow
          onMoveEnd={moved}
          nodes={drawnNodes}
          edges={edges}
          nodeTypes={nodeTypes}
          edgeTypes={edgeTypes}
          zoomOnDoubleClick={false}
          onPaneClick={p.deselect}
          onNodeClick={(event, node) => clickNode(p, event.target as Element, node)}
          onNodeDragStop={(_, node) => {
            if (readOnly) return;
            p.setPositions({ ...positionsRef.current, [layoutKey + node.id]: node.position });
            setDragPositions((value) => {
              const next = { ...value };
              delete next[node.id];
              return next;
            });
          }}
          onNodesChange={(changes) => {
            setMeasurements((previous) => updateWorkflowMeasurements(previous, changes));
            const moved = readOnly
              ? []
              : changes.filter((change) => change.type === 'position' && change.position);
            if (moved.length)
              setDragPositions((value) => {
                const next = { ...value };
                for (const change of moved)
                  if (change.type === 'position' && change.position)
                    next[change.id] = change.position;
                return next;
              });
          }}
          onConnect={(connection) => {
            if (readOnly) return;
            const source = projection.nodes.find((n) => n.id === connection.source);
            const target = projection.nodes.find((n) => n.id === connection.target);
            if (source && target) p.reorder?.(source.owner, target.owner);
          }}
          nodesDraggable={!readOnly}
          nodesConnectable={!readOnly}
          minZoom={0.15}
          maxZoom={1.8}
          deleteKeyCode={null}
          edgesReconnectable={false}
          proOptions={{ hideAttribution: true }}
          ariaLabelConfig={{
            'controls.fitView.ariaLabel': 'Fit workflow',
            'controls.zoomIn.ariaLabel': 'Zoom in',
            'controls.zoomOut.ariaLabel': 'Zoom out',
          }}
        >
          <Background gap={24} size={1} color="var(--grid)" />
          <Controls showInteractive={false} onFitView={groups.fit} />
        </ReactFlow>
        {error && (
          <div className="canvas-error" role="alert">
            {error}
          </div>
        )}
      </div>
    </section>
  );
}

/** A short, stable key for one visible topology, under which its manual positions are kept. */
function layoutKeyFor(signature: string) {
  let first = 2166136261,
    second = 5381;
  for (let index = 0; index < signature.length; index++) {
    first = Math.imul(first ^ signature.charCodeAt(index), 16777619);
    second = Math.imul(second, 33) ^ signature.charCodeAt(index);
  }
  return `workflow-layout-v2:${signature.length}:${first >>> 0}:${second >>> 0}:`;
}

function fitRenderedLayout(
  nodes: readonly Node[],
  canvas: HTMLDivElement,
  setViewport: ReturnType<typeof useReactFlow>['setViewport']
) {
  if (!nodes.length) return;
  // Declared rectangles belong to this layout; measured sizes may still describe the old one.
  const x = Math.min(...nodes.map((node) => node.position.x));
  const y = Math.min(...nodes.map((node) => node.position.y));
  const bounds = {
    x,
    y,
    width: Math.max(...nodes.map((node) => node.position.x + (node.width ?? 0))) - x,
    height: Math.max(...nodes.map((node) => node.position.y + (node.height ?? 0))) - y,
  };
  void setViewport(
    getViewportForBounds(bounds, canvas.clientWidth, canvas.clientHeight, 0.15, 0.9, 0.12),
    { duration: 180 }
  );
}

function useCanvasView(p: WorkflowCanvasProps, readOnly: boolean) {
  const [collapsed, setCollapsed] = useState<Set<string>>(() =>
    p.view
      ? new Set(p.view.collapsed)
      : readOnly
        ? collapsedRunGroups(p.document.graph.root, p.observation?.nodes)
        : new Set()
  );
  const initialViewport = useRef(p.view?.viewport);
  const viewport = useRef(p.view?.viewport);
  const viewChanged = useRef(p.onViewChange);
  viewChanged.current = p.onViewChange;
  const collapsedRef = useRef(collapsed);
  collapsedRef.current = collapsed;
  useEffect(() => {
    viewChanged.current?.({ collapsed: [...collapsed], viewport: viewport.current });
  }, [collapsed]);
  function moved(_: unknown, next: Viewport) {
    viewport.current = next;
    viewChanged.current?.({ collapsed: [...collapsedRef.current], viewport: next });
  }
  return { collapsed, setCollapsed, initialViewport, moved };
}

type GroupAnchor = {
  owner: string;
  position: XYPosition;
  entry?: { id: string; position: XYPosition };
  /** The user asked for a fit meanwhile: the finished layout is fitted instead. */
  fit?: boolean;
};

// Toggling one group keeps the user's zoom: remember where the group is drawn now, and the
// node before it, which an expanded choice may hang its outcomes on instead of its own node.
// The group is then placed from where the canvas draws the new layout, never from React Flow's
// store, which learns a layout only after a render and may still hold temporary positions.
function useGroupToggles(
  projection: ReturnType<typeof compactWorkflow>,
  root: GraphNode,
  setCollapsed: Dispatch<SetStateAction<Set<string>>>
) {
  const { setViewport, getViewport } = useReactFlow();
  const anchor = useRef<GroupAnchor | undefined>(undefined);
  const drawn = useRef<Record<string, XYPosition>>({});
  function remember(name: string) {
    const id = workflowGroupNodeId(projection, name);
    const position = id ? drawn.current[id] : undefined;
    const entryId = workflowGroupEntryId(projection, name);
    const entry = entryId ? drawn.current[entryId] : undefined;
    anchor.current = position && {
      owner: name,
      position,
      entry: entryId && entry ? { id: entryId, position: entry } : undefined,
    };
  }
  return {
    collapse(name: string) {
      remember(name);
      setCollapsed((value) => new Set(value).add(name));
    },
    expand(name: string) {
      remember(name);
      setCollapsed((value) => {
        const next = new Set(value);
        next.delete(name);
        return next;
      });
    },
    collapseAll() {
      anchor.current = undefined;
      setCollapsed(collapsedWorkflowGroups(root));
    },
    expandAll() {
      anchor.current = undefined;
      setCollapsed(new Set());
    },
    forget() {
      anchor.current = undefined;
    },
    /** Whether a toggle is still waiting for its layout to be drawn. */
    armed: () => anchor.current !== undefined,
    /** The user asked for a fit: a pending toggle fits the finished layout instead of anchoring. */
    fit() {
      if (anchor.current) anchor.current = { ...anchor.current, fit: true };
    },
    /** Records where every canvas node is drawn in this render. */
    track(nodes: readonly Node[]) {
      drawn.current = Object.fromEntries(nodes.map((node) => [node.id, node.position]));
    },
    /** Places the pending toggle now that its layout is drawn, or fits the graph if asked to. */
    settle(fit: () => void) {
      const kept = anchor.current;
      anchor.current = undefined;
      if (!kept) return;
      if (kept.fit) return fit();
      const id = workflowGroupNodeId(projection, kept.owner);
      const [before, after] = id
        ? [kept.position, drawn.current[id]]
        : [kept.entry?.position, kept.entry && drawn.current[kept.entry.id]];
      if (before && after) void setViewport(anchoredViewport(getViewport(), before, after));
    },
  };
}
