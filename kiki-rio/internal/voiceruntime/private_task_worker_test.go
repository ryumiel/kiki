package voiceruntime

import (
	"context"
	"testing"
)

func TestCurrentJobReplacesRetiredPendingJob(t *testing.T) {
	for _, buffered := range []bool{false, true} {
		retired, retire := context.WithCancel(context.Background())
		var worker PrivateTaskWorker[int, int]
		if !worker.Enqueue(retired, 2) {
			t.Fatal("old job was not queued")
		}
		retire()
		if !buffered {
			worker.take()
		}
		if !worker.Enqueue(context.Background(), 3) {
			t.Fatalf("fresh job rejected with retired job buffered=%v", buffered)
		}
		if got := worker.take(); got == nil || got.job != 3 {
			t.Fatalf("fresh job did not replace canceled job with buffered=%v", buffered)
		}
	}
}
