/** Shared TypeScript contracts for target management, suggestions, and visibility state. */
export interface TargetCatalog {
  targets: string[];
  hidden: string[];
  editable: boolean;
  canBrowse: boolean;
}

export interface RepoSuggestion {
  path: string;
  name: string;
  kind: 'repo' | 'factory' | 'dir';
  alreadyAdded: boolean;
}

export interface TargetMutationResult {
  ok?: boolean;
  path?: string;
  name?: string;
  kind?: string;
  removed?: boolean;
  targetsChanged?: boolean;
  targets?: string[];
  hidden?: string[];
  error?: string;
}

export interface BrowseFolderResult {
  cancelled?: boolean;
  path?: string;
  name?: string;
  kind?: string;
  error?: string;
}

export interface TargetState {
  hiddenTargets: Set<string>;
  shownAutoTargets: Set<string>;
  configuredTargets: Set<string>;
  targetsEditable: boolean;
  canBrowseTargets: boolean;
}
