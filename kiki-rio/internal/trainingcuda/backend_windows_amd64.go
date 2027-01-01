//go:build training_cuda && cgo

package trainingcuda

/*
#include <windows.h>
#include <stdlib.h>
#include "sonic/sonic.h"

typedef int (__cdecl *espeak_init_fn)(int, int, const char *, int);
typedef int (__cdecl *espeak_voice_fn)(const char *);
typedef const char *(__cdecl *espeak_phonemes_fn)(const void **, int, int);
typedef int (__cdecl *espeak_end_fn)(void);

static espeak_phonemes_fn phonemes;
static espeak_end_fn end_espeak;

static int begin_espeak(uintptr_t handle, const char *data_parent) {
	HMODULE dll = (HMODULE)handle;
	espeak_init_fn init = (espeak_init_fn)GetProcAddress(dll, "espeak_Initialize");
	espeak_voice_fn voice = (espeak_voice_fn)GetProcAddress(dll, "espeak_SetVoiceByName");
	espeak_phonemes_fn translate = (espeak_phonemes_fn)GetProcAddress(dll, "espeak_TextToPhonemes");
	espeak_end_fn end = (espeak_end_fn)GetProcAddress(dll, "espeak_Terminate");
	if (!init || !voice || !translate || !end) return -1;
	if (init(2, 0, data_parent, 0x8000) <= 0) return -2;
	if (voice("en-us") != 0) {
		end();
		return -3;
	}
	phonemes = translate;
	end_espeak = end;
	return 0;
}

static const char *next_phones(void **cursor) {
	return phonemes((const void **)cursor, 1, 2);
}

static void finish_espeak(void) {
	if (end_espeak) end_espeak();
	phonemes = NULL;
	end_espeak = NULL;
}

static HMODULE load_local_dll(const wchar_t *path, DWORD *error) {
	HMODULE dll = LoadLibraryExW(path, NULL,
		LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
	if (!dll) *error = GetLastError();
	return dll;
}
*/
import "C"

import (
	"context"
	"crypto/sha256"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"math"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"unicode/utf8"
	"unsafe"

	ort "github.com/yalue/onnxruntime_go"
)

const (
	modelName = "kokoro-82m-streaming-b96-fp16.onnx"
	modelHash = "7ca511a0821589124870723dc90672624b587910c1ed44659cc1c7b6e29131aa"
	vocabHash = "77a02c8e164413299b4b4c403b14f8e0e1c1b727db4d46a09d6327b861060a34"
	voiceHash = "162b035ed91cfc48b6046982184c645f72edcdd1b82843347f605d7bf7b15716"
	voiceRows = 510
)

var nativeActive atomic.Bool

// nativeActive serializes initialization and every subsequent user. Keep the
// ORT environment and its dependencies loaded until process exit: the CUDA
// provider has thread-local caches and Go workers can outlive many sessions.
// A role owns its session, never the process-wide provider stack.
var processRuntime struct {
	dir  string
	dlls dllRefs
}

type dllRefs []C.HMODULE

// Config identifies explicitly provisioned, trusted local directories.
type Config struct {
	Instructor bool   // Select the pinned af_heart voice instead of Tower.
	RuntimeDir string // ORT, CUDA and cuDNN DLLs
	EnglishDir string // eSpeak NG DLL and espeak-ng-data
	AssetDir   string // b96 model, tokenizer.json and the selected voice matrix
	DeviceID   int
}

// Backend owns the native session and serializes calls into the English frontend.
type Backend struct {
	mu         sync.Mutex
	lifetime   context.Context
	cancel     context.CancelFunc
	ownsNative bool
	dlls       dllRefs
	espeak     bool
	session    *ort.DynamicAdvancedSession
	pipeline   voicePipeline
}

// Open initializes one strict CUDA session for local Training role speech.
func Open(cfg Config) (_ *Backend, err error) {
	return open(cfg, "")
}

func open(cfg Config, profile string) (_ *Backend, err error) {
	if !filepath.IsAbs(cfg.RuntimeDir) || !filepath.IsAbs(cfg.EnglishDir) || !filepath.IsAbs(cfg.AssetDir) || cfg.DeviceID < 0 {
		return nil, errors.New("Training CUDA requires absolute runtime, English and asset directories and a nonnegative device")
	}
	if !nativeActive.CompareAndSwap(false, true) {
		return nil, errors.New("Training CUDA is already open")
	}
	lifetime, cancel := context.WithCancel(context.Background())
	b := &Backend{lifetime: lifetime, cancel: cancel, ownsNative: true}
	defer func() {
		if err != nil {
			b.Close()
		}
	}()
	model := filepath.Join(cfg.AssetDir, modelName)
	if err := verifyModel(model); err != nil {
		return nil, fmt.Errorf("Training model: %w", err)
	}
	if err := b.loadAssets(cfg.AssetDir, cfg.Instructor); err != nil {
		return nil, fmt.Errorf("Training voice assets: %w", err)
	}
	if err := ensureRuntime(cfg.RuntimeDir); err != nil {
		return nil, fmt.Errorf("CUDA initialization: %w", err)
	}
	if err := b.openEnglish(cfg.EnglishDir); err != nil {
		return nil, fmt.Errorf("English initialization: %w", err)
	}
	if err := b.openCUDA(model, cfg.DeviceID, profile); err != nil {
		return nil, fmt.Errorf("CUDA initialization: %w", err)
	}
	b.pipeline.phonemize = phonemize
	b.pipeline.infer = b.infer
	b.pipeline.stretch = stretch
	return b, nil
}

func verifyModel(path string) error {
	f, err := os.Open(path)
	if err != nil {
		return err
	}
	defer f.Close()
	const size = 219408276
	hash := sha256.New()
	n, err := io.Copy(hash, io.LimitReader(f, size+1))
	if err != nil {
		return err
	}
	if n != size || fmt.Sprintf("%x", hash.Sum(nil)) != modelHash {
		return errors.New("b96 model checksum mismatch")
	}
	return nil
}

func checkedBytes(dir, name, checksum string, limit int64) ([]byte, error) {
	f, err := os.Open(filepath.Join(dir, name))
	if err != nil {
		return nil, err
	}
	defer f.Close()
	data, err := io.ReadAll(io.LimitReader(f, limit+1))
	if err != nil {
		return nil, err
	}
	if int64(len(data)) > limit || fmt.Sprintf("%x", sha256.Sum256(data)) != checksum {
		return nil, fmt.Errorf("%s checksum mismatch", name)
	}
	return data, nil
}

func (b *Backend) loadAssets(dir string, instructor bool) error {
	data, err := checkedBytes(dir, "tokenizer.json", vocabHash, 1<<20)
	if err != nil {
		return err
	}
	b.pipeline.vocab, err = readVocab(data)
	if err != nil {
		return err
	}
	voice := make([]float32, voiceRows*styleWidth)
	name, hash := "am_adam.bin", voiceHash
	if instructor {
		name, hash = "af_heart.bin", "d583ccff3cdca2f7fae535cb998ac07e9fcb90f09737b9a41fa2734ec44a8f0b"
	}
	data, err = checkedBytes(dir, name, hash, int64(len(voice)*4))
	if err != nil {
		return err
	}
	n, err := binary.Decode(data, binary.LittleEndian, voice)
	if err != nil || n != len(data) {
		return fmt.Errorf("invalid %s matrix", name)
	}
	b.pipeline.voice = voice
	return nil
}

func (refs *dllRefs) load(path string) (C.HMODULE, error) {
	name, err := syscall.UTF16FromString(path)
	if err != nil {
		return nil, err
	}
	var code C.DWORD
	dll := C.load_local_dll((*C.wchar_t)(unsafe.Pointer(&name[0])), &code)
	if dll == nil {
		return nil, fmt.Errorf("load %s: %w", filepath.Base(path), syscall.Errno(code))
	}
	*refs = append(*refs, dll)
	return dll, nil
}

func (refs *dllRefs) release() {
	for i := len(*refs) - 1; i >= 0; i-- {
		C.FreeLibrary((*refs)[i])
	}
	*refs = nil
}

func ensureRuntime(dir string) error {
	dir = filepath.Clean(dir)
	if processRuntime.dir != "" {
		if dir != processRuntime.dir {
			return errors.New("restart Rio before changing the Training CUDA runtime directory")
		}
		return nil
	}
	var refs dllRefs
	// ORT loads its CUDA provider after registering the provider host API.
	// Preload its local dependencies without loading the provider ahead of ORT.
	for _, name := range []string{
		"cudart64_12.dll", "cublas64_12.dll", "cublasLt64_12.dll", "cufft64_11.dll", "cudnn64_9.dll",
		"cudnn_graph64_9.dll", "cudnn_engines_precompiled64_9.dll", "cudnn_engines_runtime_compiled64_9.dll",
		"cudnn_heuristic64_9.dll", "cudnn_ops64_9.dll", "cudnn_cnn64_9.dll", "cudnn_adv64_9.dll",
		"onnxruntime.dll",
	} {
		if _, err := refs.load(filepath.Join(dir, name)); err != nil {
			refs.release()
			return err
		}
	}
	ort.SetSharedLibraryPath(filepath.Join(dir, "onnxruntime.dll"))
	if err := ort.InitializeEnvironment(); err != nil {
		refs.release()
		return err
	}
	processRuntime.dir = dir
	processRuntime.dlls = refs
	return nil
}

func (b *Backend) openEnglish(dir string) error {
	dll, err := b.dlls.load(filepath.Join(dir, "espeak-ng.dll"))
	if err != nil {
		return err
	}
	data := C.CString(dir)
	defer C.free(unsafe.Pointer(data))
	if code := C.begin_espeak(C.uintptr_t(uintptr(unsafe.Pointer(dll))), data); code != 0 {
		return fmt.Errorf("eSpeak en-US setup failed (%d)", code)
	}
	b.espeak = true
	return nil
}

func phonemize(text string) (string, error) {
	var result strings.Builder
	for len(text) > 0 {
		end := phonemeClauseEnd(text)
		if words := strings.TrimSpace(text[:end]); words != "" {
			if result.Len() > 0 {
				result.WriteByte(' ')
			}
			if err := appendPhones(&result, words); err != nil {
				return "", err
			}
		}
		if end == len(text) {
			break
		}
		result.WriteByte(text[end])
		text = text[end+1:]
	}
	return result.String(), nil
}

func phonemeClauseEnd(text string) int {
	for i := 0; i < len(text); i++ {
		switch text[i] {
		case '.':
			// Let eSpeak speak the decimal separator as part of the number.
			if i > 0 && i+1 < len(text) && '0' <= text[i-1] && text[i-1] <= '9' &&
				'0' <= text[i+1] && text[i+1] <= '9' {
				continue
			}
			return i
		case ',', '!', '?', ';', ':':
			return i
		}
	}
	return len(text)
}

func appendPhones(result *strings.Builder, text string) error {
	input := C.CString(text)
	defer C.free(unsafe.Pointer(input))
	cursor := unsafe.Pointer(input)
	for calls := 0; cursor != nil; calls++ {
		if calls == 32 {
			return errors.New("eSpeak did not finish the clause")
		}
		part := strings.TrimSpace(C.GoString(C.next_phones(&cursor)))
		if part != "" {
			if calls > 0 {
				result.WriteByte(' ')
			}
			result.WriteString(part)
		}
	}
	return nil
}

func (b *Backend) openCUDA(model string, device int, profile string) error {
	options, err := ort.NewSessionOptions()
	if err != nil {
		return err
	}
	defer options.Destroy()
	if err := options.AddSessionConfigEntry("session.disable_cpu_ep_fallback", "1"); err != nil {
		return err
	}
	if profile != "" {
		if err := options.EnableProfiling(profile); err != nil {
			return err
		}
	}
	cuda, err := ort.NewCUDAProviderOptions()
	if err != nil {
		return err
	}
	defer cuda.Destroy()
	if err := cuda.Update(map[string]string{"device_id": fmt.Sprint(device)}); err != nil {
		return err
	}
	if err := options.AppendExecutionProviderCUDA(cuda); err != nil {
		return err
	}
	b.session, err = ort.NewDynamicAdvancedSession(model,
		[]string{"input_ids", "style", "speed", "input_lengths"},
		[]string{"waveform", "duration"}, options)
	return err
}

// Synthesize returns mono PCM16. Only an explicit slow repeat uses Sonic.
func (b *Backend) Synthesize(ctx context.Context, text string, slow bool) ([]int16, error) {
	if !utf8.ValidString(text) {
		return nil, errors.New("invalid Training speech UTF-8")
	}
	if b.lifetime == nil || b.lifetime.Err() != nil {
		return nil, errors.New("Training CUDA has closed")
	}
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.lifetime.Err() != nil {
		return nil, errors.New("Training CUDA has closed")
	}
	run, cancel := context.WithCancel(ctx)
	defer cancel()
	stop := context.AfterFunc(b.lifetime, cancel)
	defer stop()
	pcm, err := b.pipeline.synthesize(run, text, slow)
	if b.lifetime.Err() != nil {
		return nil, context.Canceled
	}
	return pcm, err
}

func (b *Backend) infer(ctx context.Context, ids []int64, style []float32, length int) ([]float32, []int64, error) {
	rate := []float32{1}
	inputLength := []int64{int64(length)}
	wave := make([]float32, waveformSize)
	frames := make([]int64, bucketSize)
	// ORT retains these Go buffers in OrtValues until the tensors are destroyed.
	var pinned runtime.Pinner
	pinned.Pin(&ids[0])
	pinned.Pin(&style[0])
	pinned.Pin(&rate[0])
	pinned.Pin(&inputLength[0])
	pinned.Pin(&wave[0])
	pinned.Pin(&frames[0])
	defer pinned.Unpin()
	input, err := ort.NewTensor(ort.NewShape(1, bucketSize), ids)
	if err != nil {
		return nil, nil, err
	}
	defer input.Destroy()
	speaker, err := ort.NewTensor(ort.NewShape(1, styleWidth), style)
	if err != nil {
		return nil, nil, err
	}
	defer speaker.Destroy()
	speed, err := ort.NewTensor(ort.NewShape(1), rate)
	if err != nil {
		return nil, nil, err
	}
	defer speed.Destroy()
	valid, err := ort.NewTensor(ort.NewShape(1), inputLength)
	if err != nil {
		return nil, nil, err
	}
	defer valid.Destroy()
	waveform, err := ort.NewTensor(ort.NewShape(waveformSize), wave)
	if err != nil {
		return nil, nil, err
	}
	defer waveform.Destroy()
	duration, err := ort.NewTensor(ort.NewShape(bucketSize), frames)
	if err != nil {
		return nil, nil, err
	}
	defer duration.Destroy()
	options, err := ort.NewRunOptions()
	if err != nil {
		return nil, nil, err
	}
	defer options.Destroy()
	if err := ctx.Err(); err != nil {
		return nil, nil, err
	}
	cancelled := make(chan struct{})
	stop := context.AfterFunc(ctx, func() {
		_ = options.Terminate()
		close(cancelled)
	})
	err = b.session.RunWithOptions([]ort.Value{input, speaker, speed, valid}, []ort.Value{waveform, duration}, options)
	if !stop() {
		<-cancelled
	}
	if ctx.Err() != nil {
		return nil, nil, ctx.Err()
	}
	if err != nil {
		return nil, nil, err
	}
	return wave, frames, nil
}

func stretch(pcm []int16) ([]int16, error) {
	if len(pcm) == 0 {
		return nil, errors.New("no speech to stretch")
	}
	stream := C.sonicCreateStream(SampleRate, 1)
	if stream == nil {
		return nil, errors.New("allocate Sonic stream")
	}
	defer C.sonicDestroyStream(stream)
	C.sonicSetSpeed(stream, 0.8)
	if C.sonicWriteShortToStream(stream, (*C.short)(unsafe.Pointer(&pcm[0])), C.int(len(pcm))) == 0 ||
		C.sonicFlushStream(stream) == 0 {
		return nil, errors.New("write or flush Sonic stream")
	}
	count := int(C.sonicSamplesAvailable(stream))
	if count < len(pcm) || count > int(math.Ceil(float64(len(pcm))*1.3))+SampleRate {
		return nil, errors.New("invalid Sonic output length")
	}
	out := make([]int16, count)
	if C.sonicReadShortFromStream(stream, (*C.short)(unsafe.Pointer(&out[0])), C.int(count)) != C.int(count) {
		return nil, errors.New("drain Sonic stream")
	}
	return out, nil
}

// Close cancels current synthesis and waits for native calls before teardown.
func (b *Backend) Close() {
	if b.cancel == nil {
		return
	}
	b.cancel()
	b.mu.Lock()
	defer b.mu.Unlock()
	if !b.ownsNative {
		return
	}
	if b.session != nil {
		_ = b.session.Destroy()
		b.session = nil
	}
	if b.espeak {
		C.finish_espeak()
		b.espeak = false
	}
	b.dlls.release()
	b.ownsNative = false
	nativeActive.Store(false)
}
