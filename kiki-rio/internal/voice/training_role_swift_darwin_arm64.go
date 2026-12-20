//go:build cgo

package voice

/*
#include <dlfcn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
#include <errno.h>

typedef struct {
	void *image;
	int32_t (*open)(const char *, const char *);
	int32_t (*synthesize)(const char *, float, int16_t *, int32_t);
	void (*close)(void);
} kokoro_api;

static kokoro_api *load_kokoro_api(const char *path, int instructor, char *why, size_t capacity) {
	kokoro_api *api = calloc(1, sizeof(*api));
	if (!api) {
		snprintf(why, capacity, "out of memory");
		return NULL;
	}
	// Swift/Objective-C runtime metadata can outlive an individual model.
	api->image = dlopen(path, RTLD_NOW | RTLD_LOCAL | RTLD_NODELETE);
	if (api->image) {
		api->open = dlsym(api->image, instructor ? "kiki_kokoro_open_instructor_v1" : "kiki_kokoro_open_v1");
		api->synthesize = dlsym(api->image, "kiki_kokoro_synthesize_v1");
		api->close = dlsym(api->image, "kiki_kokoro_close_v1");
		if (api->open && api->synthesize && api->close) return api;
		snprintf(why, capacity, "incompatible Kokoro bridge ABI (v1 required)");
		dlclose(api->image);
	} else {
		snprintf(why, capacity, "%s", dlerror());
	}
	free(api);
	return NULL;
}
static void release_kokoro_api(kokoro_api *api) {
	dlclose(api->image);
	free(api);
}
static int32_t open_kokoro(kokoro_api *api, const char *model, const char *english) {
	return api->open(model, english);
}
static int32_t synthesize_kokoro(kokoro_api *api, const char *text, float speed, int16_t *pcm, int32_t capacity, int notify, int gate) {
	// The qualification fixture observes entry across the cgo boundary.
	if (notify >= 0 && write(notify, "S", 1) != 1) return -1;
	int32_t result = api->synthesize(text, speed, pcm, capacity);
	// Hold the native return even when inference finishes immediately.
	// The test closes its writer after the worker acknowledges retirement.
	if (gate >= 0) {
		char unused;
		ssize_t n;
        do { n = read(gate, &unused, 1); } while (n < 0 && errno == EINTR);
        if (n != 0) return -1;
	}
	return result;
}
static void close_kokoro(kokoro_api *api) {
	api->close();
	release_kokoro_api(api);
}
*/
import "C"

import (
	"bytes"
	"context"
	"fmt"
	"log"
	"os"
	"path/filepath"
	"runtime"
	"unsafe"
)

type nativeSwiftSpeech struct {
	api         *C.kokoro_api
	entry, gate *os.File // optional qualification pipes, owned by the serial worker
}

const swiftTrainingVoiceBuilt = true

func openSwiftRoleVoice(ctx context.Context) (trainingRoleVoice, error) {
	return newSwiftRoleVoice(ctx, func() (swiftSpeechSession, error) {
		root := os.Getenv("RIO_TRAINING_SWIFT_DIR")
		if root == "" {
			exe, err := os.Executable()
			if err != nil {
				log.Printf("Training Kokoro cannot locate the Rio executable: %v", err)
				return nil, errTrainingVoice
			}
			root = filepath.Dir(exe)
		}
		session, err := loadSwiftVoice(root, instructorVoice(ctx))
		if err != nil {
			log.Printf("Training Kokoro: %v. Install the macOS Training resources alongside Rio or set RIO_TRAINING_SWIFT_DIR to their absolute directory.", err)
			return nil, errTrainingVoice
		}
		return session, nil
	})
}

func loadSwiftSpeech(root string) (swiftSpeechSession, error) {
	return loadSwiftVoice(root, false)
}

func loadSwiftVoice(root string, instructor bool) (swiftSpeechSession, error) {
	if !filepath.IsAbs(root) {
		return nil, fmt.Errorf("resource directory %q must be absolute", root)
	}
	metal := filepath.Join(root, "mlx.metallib")
	info, err := os.Stat(metal)
	if err != nil {
		return nil, err
	}
	if !info.Mode().IsRegular() || info.Size() == 0 {
		return nil, fmt.Errorf("invalid Metal library %q", metal)
	}
	libPath := C.CString(filepath.Join(root, "libKikiKokoro.dylib"))
	defer C.free(unsafe.Pointer(libPath))
	var diagnostic [1024]C.char
	var selected C.int
	if instructor {
		selected = 1
	}
	api := C.load_kokoro_api(libPath, selected, &diagnostic[0], C.size_t(len(diagnostic)))
	if api == nil {
		return nil, fmt.Errorf("load libKikiKokoro.dylib: %s", C.GoString(&diagnostic[0]))
	}
	model := C.CString(filepath.Join(root, "kokoro", "model"))
	defer C.free(unsafe.Pointer(model))
	english := C.CString(filepath.Join(root, "kokoro", "english"))
	defer C.free(unsafe.Pointer(english))
	if status := C.open_kokoro(api, model, english); status != 0 {
		C.release_kokoro_api(api)
		return nil, fmt.Errorf("open local Kokoro model, selected voice and English resources under %q (Swift status %d)", root, status)
	}
	return &nativeSwiftSpeech{api: api}, nil
}

func (s *nativeSwiftSpeech) synthesize(text string, slow bool, maxBytes int) ([]byte, error) {
	phrase := C.CString(text)
	defer C.free(unsafe.Pointer(phrase))
	speed := C.float(1)
	if slow {
		speed = 0.8
	}
	// Swift awaits GPU completion before returning. All memory visible to its
	// async task is native-owned for the entire call, even after Go cancellation.
	pcm := C.malloc(C.size_t(maxBytes))
	defer C.free(pcm)
	notify, gate := C.int(-1), C.int(-1)
	if s.entry != nil {
		notify = C.int(s.entry.Fd())
		defer runtime.KeepAlive(s.entry)
		s.entry = nil
	}
	if s.gate != nil {
		gate = C.int(s.gate.Fd())
		defer runtime.KeepAlive(s.gate)
		s.gate = nil
	}
	n := C.synthesize_kokoro(s.api, phrase, speed, (*C.int16_t)(pcm), C.int32_t(maxBytes/2), notify, gate)
	if n == -2 {
		return nil, errSwiftContextLength
	}
	if n <= 0 || int(n) > maxBytes/2 {
		log.Printf("Training Kokoro synthesis failed (Swift result %d)", n)
		return nil, errTrainingVoice
	}
	raw := C.GoBytes(pcm, C.int(n*2))
	if len(bytes.Trim(raw, "\x00")) == 0 {
		return nil, errTrainingVoice
	}
	return raw, nil
}

func (s *nativeSwiftSpeech) close() { C.close_kokoro(s.api) }
