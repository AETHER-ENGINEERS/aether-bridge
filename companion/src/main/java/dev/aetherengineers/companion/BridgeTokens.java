package dev.aetherengineers.companion;

import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.HexFormat;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import javax.crypto.Mac;
import javax.crypto.spec.SecretKeySpec;

/**
 * Checks the token the bridge puts in the handshake's host name, after a NUL:
 * {@code AB1|<name>|<xuid>|<unix seconds>|<nonce>|<hex HMAC-SHA256 of everything before it>}, keyed with the
 * shared secret. A token is accepted once, within two minutes of its time.
 */
public final class BridgeTokens {
    public static final String MARK = "AB1|";
    private static final long WINDOW_SECONDS = 120;
    private final byte[] secret;
    private final Map<String, Long> seen = new ConcurrentHashMap<>();

    public BridgeTokens(byte[] secret) {
        this.secret = secret;
    }

    /** The identity in {@code hostName}, or null if it carries no valid bridge token. */
    public BridgeIdentity check(String hostName) {
        int at = hostName.indexOf('\0' + MARK);
        if (at < 0) return null;
        String token = hostName.substring(at + 1);
        int end = token.indexOf('\0');
        if (end >= 0) token = token.substring(0, end);
        int cut = token.lastIndexOf('|');
        if (cut < 0) return null;
        String signed = token.substring(0, cut);
        byte[] given;
        try {
            given = HexFormat.of().parseHex(token.substring(cut + 1));
        } catch (IllegalArgumentException e) {
            return null;
        }
        if (!MessageDigest.isEqual(given, hmac(signed))) return null;
        String[] f = signed.split("\\|", -1);
        if (f.length != 5) return null;
        long now = System.currentTimeMillis() / 1000;
        long xuid, time;
        try {
            xuid = Long.parseLong(f[2]);
            time = Long.parseLong(f[3]);
        } catch (NumberFormatException e) {
            return null;
        }
        if (Math.abs(now - time) > WINDOW_SECONDS) return null;
        seen.values().removeIf(t -> now - t > 2 * WINDOW_SECONDS);
        if (seen.putIfAbsent(f[4], time) != null) return null; // replayed
        return new BridgeIdentity(f[1], xuid);
    }

    byte[] hmac(String s) {
        try {
            Mac mac = Mac.getInstance("HmacSHA256");
            mac.init(new SecretKeySpec(secret, "HmacSHA256"));
            return mac.doFinal(s.getBytes(StandardCharsets.UTF_8));
        } catch (Exception e) {
            throw new IllegalStateException(e);
        }
    }
}
