package agent

import (
	"context"
	"log/slog"
	"sync"
	"time"

	"github.com/coder/acp-go-sdk"
)

const (
	// updateDepthWarn is the queue depth at which a warning is logged, once
	// per time the queue grows past it from empty.
	updateDepthWarn = 10000
	// updateCloseGrace is how long the queue stays open after the ACP
	// connection closes. The SDK keeps running notifications it already read
	// for up to 5 s after that (notificationQueueDrainTimeout), and each of
	// them is still queued here.
	updateCloseGrace = 6 * time.Second
)

type queuedUpdate struct {
	sessionID string
	update    acp.SessionUpdate
}

// updateQueue hands the session updates of one process from the SDK's
// notification goroutine to a single delivery goroutine that calls
// Handler.Update. The SDK runs notification handlers one at a time and
// closes the connection when 1024 notifications wait behind a slow handler,
// so SessionUpdate must only append here and return.
//
// Order is the order of push. There is no bound: nothing is dropped and the
// SDK is never blocked. Only updates that reach the handler are queued
// (load replay is filtered before push), so the depth is the number of live
// updates the handler has not yet taken, which grows only while Handler.Update
// is slower than the agent. Crossing updateDepthWarn is logged.
type updateQueue struct {
	handler Handler

	mu        sync.Mutex
	cond      *sync.Cond
	items     []queuedUpdate
	enqueued  uint64 // updates accepted by push
	delivered uint64 // updates whose Handler.Update call has returned
	closed    bool
	warned    bool
}

func newUpdateQueue(h Handler) *updateQueue {
	q := &updateQueue{handler: h}
	q.cond = sync.NewCond(&q.mu)
	return q
}

// push appends one update. It reports false when the queue is closed.
func (q *updateQueue) push(sessionID string, u acp.SessionUpdate) bool {
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.closed {
		return false
	}
	q.items = append(q.items, queuedUpdate{sessionID, u})
	q.enqueued++
	if len(q.items) >= updateDepthWarn && !q.warned {
		q.warned = true
		slog.Warn("agent update queue is growing: the chat handler is slower than the agent", "queued", len(q.items))
	}
	q.cond.Broadcast()
	return true
}

// close stops accepting updates. run returns after it delivered the rest.
func (q *updateQueue) close() {
	q.mu.Lock()
	q.closed = true
	q.cond.Broadcast()
	q.mu.Unlock()
}

// run delivers updates in order until the queue is closed and empty.
func (q *updateQueue) run() {
	for {
		q.mu.Lock()
		for len(q.items) == 0 && !q.closed {
			q.cond.Wait()
		}
		if len(q.items) == 0 {
			q.mu.Unlock()
			return
		}
		it := q.items[0]
		q.items[0] = queuedUpdate{}
		q.items = q.items[1:]
		if len(q.items) == 0 {
			q.items = nil // release the backing array after a burst
			q.warned = false
		}
		q.mu.Unlock()

		q.handler.Update(it.sessionID, it.update)

		q.mu.Lock()
		q.delivered++
		q.cond.Broadcast()
		q.mu.Unlock()
	}
}

// watermark returns the number of updates accepted so far.
func (q *updateQueue) watermark() uint64 {
	q.mu.Lock()
	defer q.mu.Unlock()
	return q.enqueued
}

// wait blocks until the handler has taken the first target updates, the
// queue is closed, or ctx ends.
func (q *updateQueue) wait(ctx context.Context, target uint64) {
	stop := context.AfterFunc(ctx, func() {
		q.mu.Lock()
		q.cond.Broadcast()
		q.mu.Unlock()
	})
	defer stop()
	q.mu.Lock()
	defer q.mu.Unlock()
	for q.delivered < target && !q.closed && ctx.Err() == nil {
		q.cond.Wait()
	}
}

// startUpdates creates the update queue of p and starts its delivery
// goroutine. The queue closes updateCloseGrace after the connection does.
func (p *process) startUpdates(h Handler) {
	if h == nil {
		return
	}
	p.updates = newUpdateQueue(h)
	go p.updates.run()
	go func() {
		<-p.conn.Done()
		time.AfterFunc(updateCloseGrace, p.updates.close)
	}()
}

// awaitUpdates blocks until every update accepted so far has been delivered
// to the handler. The SDK finishes the notifications that arrived before a
// response or a request before it returns the response or runs the request
// handler, and those notifications have been queued by then. Waiting here
// keeps that order across the queue.
func (p *process) awaitUpdates(ctx context.Context) {
	if p.updates != nil {
		p.updates.wait(ctx, p.updates.watermark())
	}
}
