package voice

import "github.com/ryumiel/kiki/kiki-rio/internal/coremodule"

func decode(line []byte) (command, error) {
	return (relayPayloadPolicy{}).decodeShared(line, false)
}

func decodeShared(line []byte, shared bool) (command, error) {
	return integrationRelayPayload.decodeShared(line, shared)
}

func decodeActivityCommand(line []byte, m object, kind string, shared bool) (command, error) {
	return integrationRelayPayload.decodeActivityCommand(line, m, kind, shared)
}

func validCoreRelayPublication(m object) bool {
	return integrationRelayPayload.validCoreRelayPublication(m)
}

func publicationDescriptors(raw []any, core bool) ([]object, bool) {
	return integrationRelayPayload.descriptors(raw, core)
}

func coreDCSDescriptor(d object) (object, bool) {
	return integrationRelayPayload.structured(d)
}

func (op *voiceOperation) fixtureApplication() *integrationOperation {
	if op.application == nil {
		op.application = newIntegrationOperation(op, coremodule.FlightNoteStore{})
	}
	app := op.application.(*integrationOperation)
	app.operation = op
	return app
}
