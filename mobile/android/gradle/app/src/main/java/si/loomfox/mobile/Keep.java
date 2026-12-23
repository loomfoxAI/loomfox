package si.loomfox.mobile;

import android.content.Context;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Log;

import java.io.File;
import java.io.FileOutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.security.KeyStore;
import java.util.Arrays;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/**
 * What the phone keeps between launches: its own Noise key pair and the computers it trusts.
 *
 * Each item is encrypted with an AES-GCM key that lives in the Android Keystore and can't be
 * exported, and the ciphertext is written to the no-backup files folder. Backups are off for the
 * whole app (allowBackup="false", and dataExtractionRules exclude everything on API 31 and up),
 * so a new phone or a restored backup never brings a pairing along: it must pair again.
 *
 * Snow needs the raw X25519 private key, which a Keystore key can't give back, so the Keystore
 * holds the key that seals it, not the Noise key itself.
 */
public final class Keep {
    private static final String TAG = "loomfox";
    private static final String ALIAS = "loomfox-keep";
    private static final int IV = 12;
    private static final int TAG_BITS = 128;

    private Keep() {}

    /** The item's text, or null when there is none or it can't be read. */
    public static String read(Context context, String name) {
        File file = file(context, name);
        if (!file.isFile()) return null;
        try {
            byte[] sealed = Files.readAllBytes(file.toPath());
            if (sealed.length <= IV) return null;
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.DECRYPT_MODE, key(), new GCMParameterSpec(TAG_BITS, sealed, 0, IV));
            cipher.updateAAD(name.getBytes(StandardCharsets.UTF_8));
            byte[] plain = cipher.doFinal(sealed, IV, sealed.length - IV);
            String text = new String(plain, StandardCharsets.UTF_8);
            Arrays.fill(plain, (byte) 0);
            return text;
        } catch (Exception e) {
            Log.e(TAG, "keep: can't read " + name + ": " + e);
            return null;
        }
    }

    /** Seals and writes the item. Returns null when it worked, or why not. */
    public static String write(Context context, String name, String text) {
        byte[] plain = text.getBytes(StandardCharsets.UTF_8);
        try {
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.ENCRYPT_MODE, key());
            cipher.updateAAD(name.getBytes(StandardCharsets.UTF_8));
            byte[] iv = cipher.getIV();
            byte[] body = cipher.doFinal(plain);
            byte[] sealed = new byte[iv.length + body.length];
            System.arraycopy(iv, 0, sealed, 0, iv.length);
            System.arraycopy(body, 0, sealed, iv.length, body.length);
            File target = file(context, name);
            File scratch = new File(target.getParentFile(), name + ".tmp");
            try (FileOutputStream out = new FileOutputStream(scratch)) {
                out.write(sealed);
                out.getFD().sync();
            }
            if (!scratch.renameTo(target)) return "couldn't save " + name;
            return null;
        } catch (Exception e) {
            return e.toString();
        } finally {
            Arrays.fill(plain, (byte) 0);
        }
    }

    public static void delete(Context context, String name) {
        //noinspection ResultOfMethodCallIgnored
        file(context, name).delete();
    }

    /** Forgets everything kept: every sealed file and the Keystore key that sealed them. */
    public static void wipe(android.app.Activity activity) {
        File[] files = new File(activity.getNoBackupFilesDir(), "keep").listFiles();
        if (files != null) {
            for (File each : files) {
                //noinspection ResultOfMethodCallIgnored
                each.delete();
            }
        }
        try {
            KeyStore store = KeyStore.getInstance("AndroidKeyStore");
            store.load(null);
            store.deleteEntry(ALIAS);
        } catch (Exception e) {
            android.util.Log.e(TAG, "wipe", e);
        }
    }

    private static File file(Context context, String name) {
        File dir = new File(context.getNoBackupFilesDir(), "keep");
        //noinspection ResultOfMethodCallIgnored
        dir.mkdirs();
        return new File(dir, name);
    }

    private static SecretKey key() throws Exception {
        KeyStore store = KeyStore.getInstance("AndroidKeyStore");
        store.load(null);
        KeyStore.Entry entry = store.getEntry(ALIAS, null);
        if (entry instanceof KeyStore.SecretKeyEntry) {
            return ((KeyStore.SecretKeyEntry) entry).getSecretKey();
        }
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        generator.init(new KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build());
        return generator.generateKey();
    }
}
