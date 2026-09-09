/**
 * TypeScript types for JSON scenario definitions
 * Defines the structure for e2e test cases and scenarios
 */

/**
 * Test mode determines how the test is executed
 * - "ipc": Direct IPC chain test (Rio → Core)
 * - "xai": xAI intent recognition test (voice → Grok → tool call)
 * - "regression": Regression harness test (historical transcript validation)
 */
export type TestMode = "ipc" | "xai" | "regression";

/**
 * Individual test case within a scenario
 * Defines input, expected output, and execution modes
 */
export type TestCase = {
  /** Human-readable test name */
  name: string;

  /** Input text (transcript or voice command) */
  input_text: string;

  /**
   * Expected function to be called
   * - "execute_comm": Radio communication intent
   * - "run_checklist": Checklist operation
   * - "system_action": System action (seat reset, overlay toggle)
   * - null: No function call expected (e.g., invalid input)
   */
  expected_function: "execute_comm" | "run_checklist" | "system_action" | null;

  /**
   * Expected intent string (e.g., "COMMS.TANKER_REQUEST_REFUEL")
   * Only validated if expected_function is not null
   */
  expected_intent: string;

  /**
   * Expected function arguments (optional)
   * Used to validate parameter values in tool calls
   */
  expected_args?: Record<string, unknown>;

  /**
   * Test modes this case should run in
   * Allows skipping tests for specific modes (e.g., Jester intents skip xAI mode)
   */
  modes: TestMode[];

  /**
   * Optional skip reason
   * If provided, test is skipped with this reason
   */
  skip_reason?: string;

  /**
   * IPC payload for mode 1 tests (optional)
   * Allows overriding the default IPC request structure
   */
  ipc_payload?: Record<string, unknown>;
};

/**
 * Complete test scenario with metadata and test cases
 * Represents the JSON scenario definition structure
 */
export type TestScenario = {
  /** Scenario metadata */
  metadata: {
    /** Scenario name (e.g., "Tanker Refueling") */
    name: string;

    /** Scenario description */
    description: string;

    /** Scenario version (e.g., "1.0.0") */
    version: string;
  };

  /** Array of test cases in this scenario */
  test_cases: TestCase[];
};
