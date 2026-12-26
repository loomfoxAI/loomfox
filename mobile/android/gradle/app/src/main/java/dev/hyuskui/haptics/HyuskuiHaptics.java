package dev.hyuskui.haptics;

import android.Manifest;
import android.app.Activity;
import android.content.Context;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.provider.Settings;
import android.util.Log;
import android.view.HapticFeedbackConstants;
import android.view.View;

/**
 * Haptics for registry/android/haptics.rs. Rust calls {@link #play} from its own thread and
 * returns at once; the feedback plays on the UI thread.
 *
 * <p>Where Android has a haptic feedback constant for the feedback, the activity's window plays
 * it with {@link View#performHapticFeedback}, which follows the person's Touch feedback setting
 * and needs no permission. The rest (a warning on every version; success and error before
 * Android 11) fall back to the vibrator's predefined effects, which need the VIBRATE permission
 * and are skipped when Touch feedback is off.
 */
public final class HyuskuiHaptics {
    private static final String TAG = "HyuskuiHaptics";

    // Kinds and styles, as registry/android/haptics.rs sends them.
    private static final int IMPACT = 0;
    private static final int SELECTION = 1;
    private static final int NOTIFICATION = 2;
    private static final int TOGGLE = 3;
    private static final int THRESHOLD = 4;

    private static final int LIGHT = 0, MEDIUM = 1, HEAVY = 2, SOFT = 3, RIGID = 4;
    private static final int SUCCESS = 0, WARNING = 1, ERROR = 2;

    /** No haptic feedback constant fits on this version: use the vibrator. */
    private static final int VIBRATE = Integer.MIN_VALUE;

    private HyuskuiHaptics() {}

    public static void play(final Activity activity, final int kind, final int style) {
        activity.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                try {
                    perform(activity, kind, style);
                } catch (Throwable t) {
                    Log.w(TAG, "Couldn't play haptic " + kind + "/" + style, t);
                }
            }
        });
    }

    private static void perform(Activity activity, int kind, int style) {
        int constant = constant(kind, style);
        if (constant == VIBRATE) {
            vibrate(activity, kind, style);
            return;
        }
        View view = activity.getWindow().getDecorView();
        boolean played = view.performHapticFeedback(constant);
        Log.d(TAG, "performHapticFeedback(" + constant + ") = " + played);
    }

    /** The haptic feedback constant for a kind and style on this version of Android. */
    private static int constant(int kind, int style) {
        int sdk = Build.VERSION.SDK_INT;
        switch (kind) {
            case IMPACT:
                switch (style) {
                    case LIGHT:
                        return HapticFeedbackConstants.CONTEXT_CLICK;
                    case MEDIUM:
                        return HapticFeedbackConstants.VIRTUAL_KEY;
                    case HEAVY:
                        return HapticFeedbackConstants.LONG_PRESS;
                    case SOFT:
                        return HapticFeedbackConstants.CLOCK_TICK;
                    case RIGID:
                        return sdk >= 27 ? HapticFeedbackConstants.KEYBOARD_RELEASE : HapticFeedbackConstants.KEYBOARD_TAP;
                    default:
                        return HapticFeedbackConstants.VIRTUAL_KEY;
                }
            case SELECTION:
                return sdk >= 34 ? HapticFeedbackConstants.SEGMENT_TICK : HapticFeedbackConstants.CLOCK_TICK;
            case NOTIFICATION:
                if (style == SUCCESS && sdk >= 30) return HapticFeedbackConstants.CONFIRM;
                if (style == ERROR && sdk >= 30) return HapticFeedbackConstants.REJECT;
                return VIBRATE;
            case TOGGLE:
                if (sdk >= 34) {
                    return style != 0 ? HapticFeedbackConstants.TOGGLE_ON : HapticFeedbackConstants.TOGGLE_OFF;
                }
                return HapticFeedbackConstants.CONTEXT_CLICK;
            case THRESHOLD:
                if (sdk >= 34) {
                    return style != 0
                            ? HapticFeedbackConstants.GESTURE_THRESHOLD_ACTIVATE
                            : HapticFeedbackConstants.GESTURE_THRESHOLD_DEACTIVATE;
                }
                return style != 0 ? HapticFeedbackConstants.CONTEXT_CLICK : HapticFeedbackConstants.CLOCK_TICK;
            default:
                return HapticFeedbackConstants.VIRTUAL_KEY;
        }
    }

    /** A notification with no haptic feedback constant: a predefined vibration. */
    private static void vibrate(Activity activity, int kind, int style) {
        View view = activity.getWindow().getDecorView();
        // Without the permission, or with Touch feedback off, play the nearest constant instead:
        // performHapticFeedback follows the setting itself.
        boolean allowed = activity.checkSelfPermission(Manifest.permission.VIBRATE) == PackageManager.PERMISSION_GRANTED;
        boolean touchFeedback = Settings.System.getInt(activity.getContentResolver(), Settings.System.HAPTIC_FEEDBACK_ENABLED, 1) != 0;
        Vibrator vibrator = (Vibrator) activity.getSystemService(Context.VIBRATOR_SERVICE);
        if (!allowed || !touchFeedback || vibrator == null || !vibrator.hasVibrator()) {
            if (!allowed) Log.w(TAG, "No VIBRATE permission; playing a click instead");
            view.performHapticFeedback(style == SUCCESS ? HapticFeedbackConstants.VIRTUAL_KEY : HapticFeedbackConstants.LONG_PRESS);
            return;
        }
        VibrationEffect effect;
        if (Build.VERSION.SDK_INT >= 29) {
            int predefined = style == SUCCESS
                    ? VibrationEffect.EFFECT_CLICK
                    : style == WARNING ? VibrationEffect.EFFECT_HEAVY_CLICK : VibrationEffect.EFFECT_DOUBLE_CLICK;
            effect = VibrationEffect.createPredefined(predefined);
        } else if (style != ERROR) {
            effect = VibrationEffect.createOneShot(style == SUCCESS ? 20 : 40, VibrationEffect.DEFAULT_AMPLITUDE);
        } else {
            // Two short pulses, the shape of EFFECT_DOUBLE_CLICK.
            effect = VibrationEffect.createWaveform(new long[] {0, 30, 100, 30}, -1);
        }
        vibrator.vibrate(effect);
        Log.d(TAG, "vibrate(" + kind + "/" + style + ")");
    }
}
