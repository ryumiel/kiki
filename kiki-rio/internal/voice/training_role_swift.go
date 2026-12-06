package voice

import (
	"context"
	"errors"
	"strings"
	"sync"
	"time"
	"unicode/utf8"
)

// The Swift bridge owns one process-wide model. End may acknowledge before its
// asynchronous Close finishes, so Start waits for the retiring GPU call and model.
var swiftRoleLease = make(chan struct{}, 1)

func waitSwiftRoleLease(ctx context.Context) (func(), error) {
	select {
	case swiftRoleLease <- struct{}{}:
		return func() { <-swiftRoleLease }, nil
	case <-ctx.Done():
		return nil, ctx.Err()
	}
}

type swiftSpeechSession interface {
	synthesize(text string, slow bool, maxBytes int) ([]byte, error)
	close()
}

type swiftSpeechRequest struct {
	ctx    context.Context
	phrase string
	slow   bool
	reply  chan swiftSpeechResult
}

type swiftSpeechResult struct {
	pcm []byte
	err error
}

type swiftRoleVoice struct {
	requests chan swiftSpeechRequest
	retired  chan struct{}
	done     chan struct{}
	once     sync.Once
}

func newSwiftRoleVoice(ctx context.Context, open func() (swiftSpeechSession, error)) (trainingRoleVoice, error) {
	ownLease := ctx.Value(reservedRoleLease{}) == nil
	if ownLease {
		if _, err := waitSwiftRoleLease(ctx); err != nil {
			return nil, err
		}
	}
	release := func() {
		if ownLease {
			<-swiftRoleLease
		}
	}
	if err := ctx.Err(); err != nil {
		release()
		return nil, err
	}
	session, err := open()
	if err != nil {
		release()
		return nil, err
	}
	if err := ctx.Err(); err != nil {
		session.close()
		release()
		return nil, err
	}
	v := &swiftRoleVoice{requests: make(chan swiftSpeechRequest), retired: make(chan struct{}), done: make(chan struct{})}
	go v.run(session, release)
	return v, nil
}

func (v *swiftRoleVoice) run(session swiftSpeechSession, release func()) {
	defer func() {
		session.close()
		release()
		close(v.done)
	}()
	for {
		select {
		case <-v.retired:
			return
		case req := <-v.requests:
			select {
			case <-v.retired:
				return
			default:
			}
			if req.ctx.Err() != nil {
				continue
			}
			pcm, err := v.synthesizeChunks(session, req)
			// The native call is synchronous and cannot be preempted. A caller
			// may already have left; never wait for it to take the result.
			select {
			case req.reply <- swiftSpeechResult{pcm, err}:
			case <-req.ctx.Done():
			case <-v.retired:
				return
			}
		}
	}
}

// Swift reports this before Kokoro inference when the English phonemes exceed
// the model context. Keep ordinary phrases intact and bisect only on this error.
var errSwiftContextLength = errors.New("phrase exceeds Kokoro context")

func (v *swiftRoleVoice) synthesizeChunks(session swiftSpeechSession, req swiftSpeechRequest) ([]byte, error) {
	var pcm []byte
	pending := []string{req.phrase}
	for len(pending) != 0 {
		if err := req.ctx.Err(); err != nil {
			return nil, err
		}
		select {
		case <-v.retired:
			return nil, errTrainingVoice
		default:
		}
		last := len(pending) - 1
		phrase := pending[last]
		pending = pending[:last]
		remaining := maxRolePCM - len(pcm)
		if remaining == 0 {
			return nil, errTrainingVoice
		}
		chunk, err := session.synthesize(phrase, req.slow, remaining)
		if err == errSwiftContextLength {
			words := strings.Fields(phrase)
			middle := len(words) / 2
			if middle == 0 {
				return nil, errTrainingVoice
			}
			// The stack pops the left half first to preserve speech order.
			pending = append(pending, strings.Join(words[middle:], " "), strings.Join(words[:middle], " "))
			continue
		}
		if err != nil {
			return nil, err
		}
		if len(chunk) == 0 || len(chunk) > remaining || len(chunk)%2 != 0 {
			return nil, errTrainingVoice
		}
		if len(pcm) == 0 {
			pcm = chunk
		} else {
			pcm = append(pcm, chunk...)
		}
	}
	return pcm, nil
}

// Training accepts plain speech. Remove square bracket delimiters before the
// English processor can interpret the input as pronunciation markup.
var swiftSpeechDelimiters = strings.NewReplacer("[", " ", "]", " ")

func (v *swiftRoleVoice) Synthesize(ctx context.Context, phrase string, slow bool) ([]byte, error) {
	if !utf8.ValidString(phrase) || strings.ContainsRune(phrase, 0) || utf8.RuneCountInString(phrase) > 1600 {
		return nil, errTrainingVoice
	}
	phrase = strings.TrimSpace(swiftSpeechDelimiters.Replace(phrase))
	if phrase == "" {
		return nil, errTrainingVoice
	}
	ctx, cancel := context.WithTimeout(ctx, 30*time.Second)
	defer cancel()
	req := swiftSpeechRequest{ctx, phrase, slow, make(chan swiftSpeechResult)}
	select {
	case <-v.retired:
		return nil, errTrainingVoice
	case <-ctx.Done():
		return nil, ctx.Err()
	case v.requests <- req:
	}
	select {
	case <-v.retired:
		return nil, errTrainingVoice
	case <-ctx.Done():
		return nil, ctx.Err()
	case result := <-req.reply:
		if err := ctx.Err(); err != nil {
			return nil, err
		}
		select {
		case <-v.retired:
			return nil, errTrainingVoice
		default:
			return result.pcm, result.err
		}
	}
}

func (v *swiftRoleVoice) Close() {
	v.once.Do(func() { close(v.retired) })
	<-v.done
}
