/* Authenticate attached provisioning CMS, never enumerate identities or sign.
 * The policy OID is kSecPolicyAppleOSXProvisioningProfileSigning:
 * apple-oss-distributions/Security, OSX/sec/Security/SecPolicy.list, policy 40.
 * No generic CA policy, caller anchors, trust exceptions, or decode-only fallback.
 */
#include <CoreFoundation/CoreFoundation.h>
#include <Security/CMSDecoder.h>
#include <Security/Security.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define MAX_CMS (8 * 1024 * 1024)
#define PROFILE_POLICY CFSTR("1.2.840.113635.100.1.40")

enum { INPUT = 10, ENVELOPE = 11, POLICY = 12, SIGNATURE = 13, TRUST = 14, OUTPUT = 15 };
typedef struct { const uint8_t *bytes; size_t length; } Slice;

/* Narrow DER envelope gate before CMSDecoder: encrypted content must never
 * trigger a private-key lookup. Accept only SignedData with attached id-data.
 * Security.framework remains the authority on the CMS signature and contents.
 */
static int take(Slice *input, uint8_t tag, Slice *value) {
    if (input->length < 2 || input->bytes[0] != tag) return 0;
    size_t position = 2, length = input->bytes[1];
    if (length & 0x80) {
        size_t count = length & 0x7f;
        if (!count || count > sizeof(size_t) || count > input->length - position) return 0;
        if (!input->bytes[position]) return 0;
        length = 0;
        for (size_t n = 0; n < count; n++) {
            if (length > SIZE_MAX >> 8) return 0;
            length = (length << 8) | input->bytes[position++];
        }
        if (length < 128) return 0;
    }
    if (length > input->length - position) return 0;
    *value = (Slice){input->bytes + position, length};
    input->bytes += position + length;
    input->length -= position + length;
    return 1;
}

static int oid(Slice *input, uint8_t last) {
    static const uint8_t prefix[] = {0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 7};
    Slice value;
    return take(input, 0x06, &value) && value.length == sizeof(prefix) + 1 &&
        !memcmp(value.bytes, prefix, sizeof(prefix)) && value.bytes[sizeof(prefix)] == last;
}

static int attached_data(Slice input, Slice *payload) {
    Slice envelope, wrapper, signed_data, ignored, content, attached;
    return take(&input, 0x30, &envelope) && !input.length && oid(&envelope, 2) &&
        take(&envelope, 0xa0, &wrapper) && !envelope.length &&
        take(&wrapper, 0x30, &signed_data) && !wrapper.length &&
        take(&signed_data, 0x02, &ignored) && take(&signed_data, 0x31, &ignored) &&
        take(&signed_data, 0x30, &content) && oid(&content, 1) &&
        take(&content, 0xa0, &attached) && !content.length &&
        take(&attached, 0x04, payload) && !attached.length && payload->length;
}

int main(int argc, char **argv) {
    (void)argv;
    if (argc != 1) return INPUT;
    uint8_t *bytes = malloc(MAX_CMS + 1);
    if (!bytes) return INPUT;
    size_t count = fread(bytes, 1, MAX_CMS + 1, stdin);
    Slice payload;
    int result = INPUT;
    CMSDecoderRef decoder = NULL;
    SecPolicyRef policy = NULL;
    SecTrustRef trust = NULL;
    CFDictionaryRef properties = NULL;
    CFDataRef content = NULL;
    if (ferror(stdin) || !count || count > MAX_CMS) goto done;
    result = ENVELOPE;
    if (!attached_data((Slice){bytes, count}, &payload)) goto done;
    result = POLICY;
    policy = SecPolicyCreateWithProperties(PROFILE_POLICY, NULL);
    if (!policy) goto done;
    properties = SecPolicyCopyProperties(policy);
    if (!properties) goto done;
    CFTypeRef actual = CFDictionaryGetValue(properties, kSecPolicyOid);
    if (!actual || !CFEqual(actual, PROFILE_POLICY)) goto done;
    result = SIGNATURE;
    if (CMSDecoderCreate(&decoder) != errSecSuccess ||
        CMSDecoderUpdateMessage(decoder, bytes, count) != errSecSuccess ||
        CMSDecoderFinalizeMessage(decoder) != errSecSuccess) goto done;
    size_t signers = 0;
    if (CMSDecoderGetNumSigners(decoder, &signers) != errSecSuccess || signers != 1) goto done;
    CMSSignerStatus status = kCMSSignerUnsigned;
    OSStatus certificate_status = errSecInternalComponent;
    /* false verifies cryptography but defers trust so networking can be disabled
     * before evaluation. A valid signature alone is never accepted. */
    if (CMSDecoderCopySignerStatus(decoder, 0, policy, false, &status, &trust,
                                   &certificate_status) != errSecSuccess ||
        status != kCMSSignerValid || certificate_status != errSecSuccess || !trust) goto done;
    result = TRUST;
    if (SecTrustSetNetworkFetchAllowed(trust, false) != errSecSuccess ||
        !SecTrustEvaluateWithError(trust, NULL)) goto done;
    SecTrustResultType trust_result = kSecTrustResultInvalid;
    if (SecTrustGetTrustResult(trust, &trust_result) != errSecSuccess ||
        trust_result != kSecTrustResultUnspecified) goto done;
    result = OUTPUT;
    if (CMSDecoderCopyContent(decoder, &content) != errSecSuccess || !content ||
        CFDataGetLength(content) != (CFIndex)payload.length ||
        memcmp(CFDataGetBytePtr(content), payload.bytes, payload.length)) goto done;
    if (fwrite(payload.bytes, 1, payload.length, stdout) != payload.length || fflush(stdout)) goto done;
    result = 0;
done:
    if (content) CFRelease(content);
    if (properties) CFRelease(properties);
    if (trust) CFRelease(trust);
    if (policy) CFRelease(policy);
    if (decoder) CFRelease(decoder);
    free(bytes);
    /* Exit codes only: never emit certificates, profile bytes, trust errors or paths. */
    return result;
}
