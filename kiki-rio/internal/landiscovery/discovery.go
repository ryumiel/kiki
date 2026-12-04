// Package landiscovery publishes Rio enrollment endpoints through the OS DNS-SD service.
package landiscovery

import (
	"context"
	"errors"
	"fmt"
	"net"
	"net/netip"
	"os"
	"strings"
)

const serviceType = "_kiki-rio._tcp"

type advertisement struct {
	address  netip.AddrPort
	ifIndex  int
	label    string
	hostname string
}

// Advertise keeps an advertisement active for the lifetime of ctx. Only the
// address of the active listener is published. No invitation data enters DNS.
func Advertise(ctx context.Context, address netip.AddrPort) error {
	if !address.Addr().IsPrivate() || address.Port() == 0 {
		return errors.New("discovery requires a private LAN listener")
	}
	ifIndex, err := interfaceIndex(address.Addr())
	if err != nil {
		return err
	}
	hostname, _ := os.Hostname()
	label := "Kiki Rio"
	if host, _, _ := strings.Cut(hostname, "."); host != "" {
		// Use a single label accepted by both Windows DNS-SD and Bonjour.
		host = strings.Map(func(r rune) rune {
			if r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9' || r == '-' {
				return r
			}
			return '-'
		}, host)
		label += " on " + host[:min(len(host), 51)]
	}
	return publish(ctx, advertisement{
		address:  address,
		ifIndex:  ifIndex,
		label:    label,
		hostname: hostname,
	})
}

func interfaceIndex(address netip.Addr) (int, error) {
	interfaces, err := net.Interfaces()
	if err != nil {
		return 0, err
	}
	index := 0
	for _, iface := range interfaces {
		if iface.Flags&(net.FlagUp|net.FlagMulticast) != net.FlagUp|net.FlagMulticast {
			continue
		}
		addrs, err := iface.Addrs()
		if err != nil {
			continue
		}
		for _, item := range addrs {
			prefix, err := netip.ParsePrefix(item.String())
			if err == nil && prefix.Addr().Unmap() == address && index != iface.Index {
				if index != 0 {
					return 0, fmt.Errorf("LAN listener address %v belongs to multiple interfaces", address)
				}
				index = iface.Index
			}
		}
	}
	if index == 0 {
		return 0, fmt.Errorf("LAN listener address %v has no active multicast interface", address)
	}
	return index, nil
}
