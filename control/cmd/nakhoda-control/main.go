package main

import (
	"context"
	"log"
	"net/http"
	"os/signal"
	"syscall"
	"time"

	"github.com/nuratix/nakhoda-opensourcs/control/internal/config"
	"github.com/nuratix/nakhoda-opensourcs/control/internal/registry"
	"github.com/nuratix/nakhoda-opensourcs/control/internal/security"
	"github.com/nuratix/nakhoda-opensourcs/control/internal/server"
)

func main() {
	cfg := config.Load()
	reg := registry.New(cfg.HeartbeatTTL)
	guard := security.NewGuard(
		cfg.AdminSecret,
		cfg.WorkerRouteSecret,
		cfg.BanDuration,
	)
	srv := server.New(cfg, reg, guard)

	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
	defer stop()

	go reg.StartProber(ctx, cfg.ProbeInterval)

	httpSrv := &http.Server{
		Addr:              cfg.ListenAddr,
		Handler:           srv.Handler(),
		ReadHeaderTimeout: 5 * time.Second,
		ReadTimeout:       10 * time.Second,
		IdleTimeout:       30 * time.Second,
	}

	go func() {
		log.Printf("nakhoda-control | Nakhoda Controller by Nuratix | listening on %s (region=%q env=%q) | docs: https://www.nuratix.com/nakhoda/docs/", cfg.ListenAddr, cfg.Region, cfg.Env)
		if err := httpSrv.ListenAndServe(); err != nil && err != http.ErrServerClosed {
			log.Fatalf("listen error: %v", err)
		}
	}()

	<-ctx.Done()
	shutdownCtx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	_ = httpSrv.Shutdown(shutdownCtx)
}
