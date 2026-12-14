# Retired Git preferences

To change User Profile, AI Persona or Response Detail, open
[General settings](../getting-started.md#edit-general-settings) in Frontend
or Integration. Confirm the paired Rio before saving. Enter any values you
want to keep manually. The other client can load the saved settings from
that Rio without a Git checkout.

## Existing files and scripts

Remove calls to `kiki-cli memory` and `kiki-rio memory` from launch scripts.
Both commands fail as unknown arguments. There is no queue publisher or
offline transfer command. The clients ignore `KIKI_MEMORY_CONFIG` and Rio
ignores `KIKI_RIO_MEMORY_CONFIG`. The old migration test and its
`KIKI_NATIVE_MEMORY_CLI` override are retired.

Keep old repositories, Markdown, configuration, keys, captures, queues and
transfer bundles in place. Startup does not import, reconcile or delete
them. If Rio is unavailable, the editor cannot load settings from those
files. [Shared Feedback](../getting-started.md#shared-rio-feedback) and
[private Markdown summaries](../getting-started.md#private-markdown-summaries)
retain their own storage and access rules.

## Proposed removal after settings cutover

The [General configuration decision](../adr/general-configuration-ownership.md)
required the shared path to work before retirement. The
[two-client verification procedure](../specs/shared-rio-conversation.md#verify-a-change-during-speech)
covers edits during speech, handoff and restart. Repeat it without a
preference repository. Check both realtime adapters and confirm that
a second Rio keeps its own settings.

The [Git reconciliation experiment](../adr/external-markdown-memory-authority.md)
remains reproducible independently of the retired preference commands.
