interface BuildInvocation {
  checkout: string;
  host: string;
  cwd: string;
  command: string[];
}
interface CompilerCapture {
  compilerMessages: string;
  compilerArtifactCount: number;
  buildFinished: { reason: "build-finished"; success: true };
}
interface BuildReceipt extends CompilerCapture {
  version: 1;
  invocation: BuildInvocation;
  processResult: { code: number | null; signal: string | null };
  selectedExecutable?: string;
}
declare const evidence: {
  captureCargoOutput(text: string): CompilerCapture;
  validateBuildCapture(
    directory: string,
    name: string,
    invocation: BuildInvocation,
  ): void;
  retainBuildOutput(
    directory: string,
    name: string,
    stdout: string,
    stderr: string,
  ): void;
  saveBuildCapture(
    directory: string,
    name: string,
    invocation: BuildInvocation,
    processResult: { code: number | null; signal: string | null },
    selectedExecutable?: string,
  ): {
    file: string;
    receipt: BuildReceipt;
  };
  captureJourneyPhases(text: string): { name: string; outcome: string }[];
};
export = evidence;
