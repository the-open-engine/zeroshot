/** Adding a map feature requires just one import here. Each folder registers its definition. */
import './edit-floaters/layer';
// Releases claim their banner's ground before markers place flags in the same landscape phase.
import './releases/layer';
import './markers/layer';
import './pipeline/layer';
import './profiles/layer';
export { registerLayer, layers, layersInPhase, layerForKind } from './catalog';
