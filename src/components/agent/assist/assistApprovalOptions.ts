import type { RemoteAssistApproveMode } from "../../../lib/types";
export const APPROVE_OPTIONS: Array<{
  value: RemoteAssistApproveMode;
  labelKey: string;
}> = [
  { value: "none", labelKey: "assist.approve.none" },
  { value: "readonly-auto", labelKey: "assist.approve.readonlyAuto" },
  { value: "every", labelKey: "assist.approve.every" },
];
