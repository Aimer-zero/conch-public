export interface ComposeSource {
  name: string;
  directory: string;
  files: string;
}

export interface ComposeTarget {
  hostId: number;
  scope: string;
  engine: string;
}

export interface ComposeDiscovery {
  target: ComposeTarget;
  projects: ComposeSource[];
}

export interface ComposeDeployment {
  id: number;
  project: string;
  environment: string;
  target: ComposeTarget;
  source: ComposeSource;
}

export interface ComposeContainer {
  id: string;
  name: string;
  image: string;
  service: string;
  state: string;
  status: string;
  ports: string;
}

export interface ComposeVersion {
  id: string;
  reference: string;
  image: string;
}

export interface ComposeObservation {
  current: ComposeVersion;
  running: boolean;
  health: "passed" | "failed" | "noResponse" | "unknown" | "unavailable";
  httpStatus: number | null;
}

export interface ComposeRelease {
  id: number;
  phase:
    | "prepared"
    | "applying"
    | "recovering"
    | "verified"
    | "failed"
    | "unknown"
    | "recovered"
    | "recoveryFailed";
  service: string;
  before: ComposeVersion;
  candidate: string;
  candidateId: string;
  port: number;
  path: string;
  observed: ComposeVersion | null;
  message: string;
  failure: string | null;
  updatedAt: number;
}
