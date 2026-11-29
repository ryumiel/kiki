package voice

import (
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/http"
	"net/url"
	"os"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"
	"unicode/utf8"
)

type trainingRoleVoice interface {
	Synthesize(context.Context, string, bool) ([]byte, error)
	Close()
}

func openTrainingRoleVoice(ctx context.Context) (trainingRoleVoice, error) {
	if runtime.GOOS == "windows" {
		return openWindowsTrainingRoleVoice(ctx, os.Getenv)
	}
	return openMLXRoleVoice(ctx, runtime.GOOS, runtime.GOARCH, os.Getenv)
}

func openMLXRoleVoice(ctx context.Context, goos, goarch string, lookup func(string) string) (trainingRoleVoice, error) {
	if ctx.Err() != nil || goos != "darwin" || goarch != "arm64" {
		return nil, errTrainingVoice
	}
	endpoint, model, voice := lookup("RIO_ROLE_VOICE_URL"), lookup("RIO_ROLE_VOICE_MODEL"), lookup("RIO_ROLE_VOICE")
	if endpoint == "" {
		endpoint = "http://127.0.0.1:21003"
	}
	if model == "" {
		model = "mlx-community/Kokoro-82M-bf16"
	}
	if voice == "" {
		voice = "am_adam"
	}
	v, err := newMLXRoleVoice(endpoint, model, voice)
	if err != nil {
		return nil, err
	}
	if ctx.Err() != nil {
		v.Close()
		return nil, errTrainingVoice
	}
	return v, nil
}

const maxRoleWAV = 5_760_044
const maxRolePCM = 2_880_000

var errTrainingVoice = errors.New("training voice unavailable")

type mlxRoleVoice struct {
	endpoint, model, voice string
	client                 *http.Client
	transport              *http.Transport
	ctx                    context.Context
	cancel                 context.CancelFunc
	once                   sync.Once
}

func newMLXRoleVoice(endpoint, model, voice string) (*mlxRoleVoice, error) {
	u, err := url.Parse(endpoint)
	if err != nil || u.Scheme != "http" || u.User != nil || u.RawQuery != "" || u.ForceQuery || strings.Contains(endpoint, "#") || u.Opaque != "" || u.Host == "" {
		return nil, errTrainingVoice
	}
	host := u.Hostname()
	if host != "localhost" && host != "127.0.0.1" && host != "::1" {
		return nil, errTrainingVoice
	}
	if port := u.Port(); port != "" {
		n, err := strconv.Atoi(port)
		if err != nil || n < 1 || n > 65535 {
			return nil, errTrainingVoice
		}
	}
	transport := &http.Transport{Proxy: nil, DisableKeepAlives: true, DialContext: func(ctx context.Context, network, address string) (net.Conn, error) {
		_, port, err := net.SplitHostPort(address)
		if err != nil {
			return nil, errTrainingVoice
		}
		if host == "localhost" {
			return (&net.Dialer{}).DialContext(ctx, "tcp", net.JoinHostPort("127.0.0.1", port))
		}
		return (&net.Dialer{}).DialContext(ctx, "tcp", net.JoinHostPort(host, port))
	}}
	ctx, cancel := context.WithCancel(context.Background())
	return &mlxRoleVoice{endpoint: strings.TrimRight(endpoint, "/") + "/v1/audio/speech", model: model, voice: voice, transport: transport, ctx: ctx, cancel: cancel,
		client: &http.Client{Transport: transport, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}}, nil
}

func (v *mlxRoleVoice) Close() { v.once.Do(func() { v.cancel(); v.transport.CloseIdleConnections() }) }

func (v *mlxRoleVoice) Synthesize(ctx context.Context, phrase string, slow bool) ([]byte, error) {
	if !utf8.ValidString(phrase) || strings.TrimSpace(phrase) == "" || utf8.RuneCountInString(phrase) > 1600 {
		return nil, errTrainingVoice
	}
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	stop := context.AfterFunc(v.ctx, cancel)
	defer stop()
	if v.ctx.Err() != nil {
		return nil, errTrainingVoice
	}
	speed := 1.0
	if slow {
		speed = 0.8
	}
	body, err := json.Marshal(map[string]any{"model": v.model, "voice": v.voice, "input": phrase, "response_format": "wav", "speed": speed, "stream": false})
	if err != nil {
		return nil, errTrainingVoice
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, v.endpoint, bytes.NewReader(body))
	if err != nil {
		return nil, errTrainingVoice
	}
	req.Header.Set("Content-Type", "application/json")
	resp, err := v.client.Do(req)
	if err != nil {
		return nil, errTrainingVoice
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK || len(resp.Header.Values("Location")) != 0 {
		return nil, errTrainingVoice
	}
	wav, err := io.ReadAll(io.LimitReader(resp.Body, maxRoleWAV+1))
	if err != nil || len(wav) > maxRoleWAV || ctx.Err() != nil {
		return nil, errTrainingVoice
	}
	return decodeTrainingRoleWAV(wav)
}

func decodeTrainingRoleWAV(wav []byte) ([]byte, error) {
	if len(wav) < 44 || string(wav[:4]) != "RIFF" || string(wav[8:12]) != "WAVE" || uint64(binary.LittleEndian.Uint32(wav[4:8])) != uint64(len(wav)-8) {
		return nil, errTrainingVoice
	}
	var pcm []byte
	format := false
	for offset := 12; offset < len(wav); {
		if len(wav)-offset < 8 {
			return nil, errTrainingVoice
		}
		size := uint64(binary.LittleEndian.Uint32(wav[offset+4:]))
		start := offset + 8
		if size > uint64(len(wav)-start) {
			return nil, errTrainingVoice
		}
		end := start + int(size)
		switch string(wav[offset : offset+4]) {
		case "fmt ":
			if format || size < 16 || binary.LittleEndian.Uint16(wav[start:]) != 1 || binary.LittleEndian.Uint16(wav[start+2:]) != 1 || binary.LittleEndian.Uint32(wav[start+4:]) != 24000 || binary.LittleEndian.Uint32(wav[start+8:]) != 48000 || binary.LittleEndian.Uint16(wav[start+12:]) != 2 || binary.LittleEndian.Uint16(wav[start+14:]) != 16 {
				return nil, errTrainingVoice
			}
			format = true
		case "data":
			if pcm != nil || size == 0 || size > maxRolePCM || size%2 != 0 {
				return nil, errTrainingVoice
			}
			pcm = bytes.Clone(wav[start:end])
		}
		offset = end + int(size%2)
		if offset > len(wav) {
			return nil, errTrainingVoice
		}
	}
	if !format || !slices.ContainsFunc(pcm, func(b byte) bool { return b != 0 }) {
		return nil, errTrainingVoice
	}
	return pcm, nil
}
