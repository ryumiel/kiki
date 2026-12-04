//go:build darwin && cgo

package landiscovery

/*
#include <arpa/inet.h>
#include <dns_sd.h>
#include <errno.h>
#include <poll.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
	DNSServiceRef connection;
	DNSServiceErrorType error;
} RioAdvertisement;

static void address_status(DNSServiceRef ref, DNSRecordRef record, DNSServiceFlags flags,
	DNSServiceErrorType error, void *context) {
	if (error) ((RioAdvertisement *)context)->error = error;
}

static void service_status(DNSServiceRef ref, DNSServiceFlags flags, DNSServiceErrorType error,
	const char *name, const char *type, const char *domain, void *context) {
	if (error) ((RioAdvertisement *)context)->error = error;
}

static void rio_advertisement_free(RioAdvertisement *ad) {
	if (ad->connection) DNSServiceRefDeallocate(ad->connection);
	free(ad);
}

static RioAdvertisement *rio_advertisement_start(const char *name, const char *type,
	const char *host, uint32_t interface, uint16_t port, const void *ip, uint16_t length) {
	int family = length == 4 ? AF_INET : AF_INET6;
	char address[INET6_ADDRSTRLEN];
	if (!inet_ntop(family, ip, address, sizeof(address))) return NULL;

	RioAdvertisement *ad = calloc(1, sizeof(*ad));
	if (!ad) return NULL;
	DNSServiceErrorType status = DNSServiceCreateConnection(&ad->connection);
	if (!status) {
		DNSRecordRef record;
		status = DNSServiceRegisterRecord(ad->connection, &record, kDNSServiceFlagsUnique,
			interface, host, length == 4 ? kDNSServiceType_A : kDNSServiceType_AAAA,
			kDNSServiceClass_IN, length, ip, 0, address_status, ad);
	}
	if (!status) {
		TXTRecordRef properties;
		TXTRecordCreate(&properties, 0, NULL);
		status = TXTRecordSetValue(&properties, "addr", (uint8_t)strlen(address), address);
		if (!status) {
			DNSServiceRef service = ad->connection;
			status = DNSServiceRegister(&service, kDNSServiceFlagsShareConnection, interface,
				name, type, "local.", host, htons(port), TXTRecordGetLength(&properties),
				TXTRecordGetBytesPtr(&properties), service_status, ad);
		}
		TXTRecordDeallocate(&properties);
	}
	if (status) {
		rio_advertisement_free(ad);
		return NULL;
	}
	return ad;
}

static int rio_advertisement_check(RioAdvertisement *ad) {
	struct pollfd socket = { DNSServiceRefSockFD(ad->connection), POLLIN, 0 };
	int ready = poll(&socket, 1, 100);
	if (ready < 0) return errno == EINTR ? ad->error : kDNSServiceErr_Unknown;
	if (ready > 0 && !(socket.revents & POLLIN)) return kDNSServiceErr_Unknown;
	if (ready > 0) {
		DNSServiceErrorType status = DNSServiceProcessResult(ad->connection);
		if (status) return status;
	}
	return ad->error;
}
*/
import "C"

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"fmt"
	"unsafe"
)

func publish(ctx context.Context, ad advertisement) error {
	name := C.CString(ad.label)
	service := C.CString(serviceType)
	var nonce [8]byte
	if _, err := rand.Read(nonce[:]); err != nil {
		return err
	}
	host := C.CString("kiki-rio-" + hex.EncodeToString(nonce[:]) + ".local.")
	defer C.free(unsafe.Pointer(name))
	defer C.free(unsafe.Pointer(service))
	defer C.free(unsafe.Pointer(host))
	if ctx.Err() != nil {
		return nil
	}
	ip := ad.address.Addr().AsSlice()
	active := C.rio_advertisement_start(name, service, host, C.uint32_t(ad.ifIndex),
		C.uint16_t(ad.address.Port()), unsafe.Pointer(&ip[0]), C.uint16_t(len(ip)))
	if active == nil {
		return fmt.Errorf("could not start Bonjour advertisement")
	}
	defer C.rio_advertisement_free(active)
	for ctx.Err() == nil {
		if status := C.rio_advertisement_check(active); status != 0 {
			return fmt.Errorf("Bonjour advertisement returned %d", int(status))
		}
	}
	return nil
}
