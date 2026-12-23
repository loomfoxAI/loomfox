package si.loomfox.mobile;

import android.Manifest;
import android.app.Activity;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.Matrix;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;
import android.util.Size;

import androidx.annotation.NonNull;
import androidx.camera.core.CameraSelector;
import androidx.camera.core.ImageAnalysis;
import androidx.camera.core.ImageProxy;
import androidx.camera.core.resolutionselector.ResolutionSelector;
import androidx.camera.core.resolutionselector.ResolutionStrategy;
import androidx.camera.lifecycle.ProcessCameraProvider;
import androidx.lifecycle.Lifecycle;
import androidx.lifecycle.LifecycleOwner;
import androidx.lifecycle.LifecycleRegistry;

import com.google.common.util.concurrent.ListenableFuture;
import com.google.mlkit.vision.barcode.BarcodeScanner;
import com.google.mlkit.vision.barcode.BarcodeScannerOptions;
import com.google.mlkit.vision.barcode.BarcodeScanning;
import com.google.mlkit.vision.barcode.common.Barcode;
import com.google.mlkit.vision.common.InputImage;

import java.nio.ByteBuffer;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * The pairing screen's camera: CameraX's image analysis with ML Kit's bundled QR reader (no Google
 * Play services needed). The app draws the camera itself, under its own viewfinder and text, so
 * each frame is also handed over, turned upright and scaled down, as RGBA.
 *
 * Rust polls: {@link #frame()} for the newest picture and {@link #code()} for a QR code read.
 */
public final class Scanner {
    private static final String TAG = "loomfox";
    /** The long side of a frame handed to the app, in pixels. */
    private static final int FRAME_LONG_SIDE = 960;

    private static final Object LOCK = new Object();
    private static byte[] latestFrame;
    private static String latestCode;
    private static Owner owner;
    private static ProcessCameraProvider provider;
    private static ExecutorService worker;
    private static BarcodeScanner reader;

    private Scanner() {}

    /** Whether the app may use the camera now. */
    public static boolean allowed(Activity activity) {
        return activity.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED;
    }

    /** Shows Android's camera prompt; poll {@link #allowed} for the answer. */
    public static void ask(Activity activity) {
        activity.runOnUiThread(() -> activity.requestPermissions(new String[] {Manifest.permission.CAMERA}, 7468));
    }

    /** Starts the back camera. Safe to call again while it runs. */
    public static void start(Activity activity) {
        new Handler(Looper.getMainLooper()).post(() -> {
            if (owner != null) return;
            owner = new Owner();
            worker = Executors.newSingleThreadExecutor();
            reader = BarcodeScanning.getClient(new BarcodeScannerOptions.Builder().setBarcodeFormats(Barcode.FORMAT_QR_CODE).build());
            ListenableFuture<ProcessCameraProvider> future = ProcessCameraProvider.getInstance(activity);
            future.addListener(() -> {
                try {
                    if (owner == null) return;
                    provider = future.get();
                    ImageAnalysis analysis = new ImageAnalysis.Builder()
                            .setResolutionSelector(new ResolutionSelector.Builder()
                                    .setResolutionStrategy(new ResolutionStrategy(new Size(1280, 720), ResolutionStrategy.FALLBACK_RULE_CLOSEST_HIGHER_THEN_LOWER))
                                    .build())
                            .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                            .setOutputImageFormat(ImageAnalysis.OUTPUT_IMAGE_FORMAT_RGBA_8888)
                            .build();
                    analysis.setAnalyzer(worker, Scanner::analyze);
                    provider.unbindAll();
                    provider.bindToLifecycle(owner, CameraSelector.DEFAULT_BACK_CAMERA, analysis);
                    owner.resume();
                } catch (Exception e) {
                    Log.e(TAG, "scanner: camera didn't start: " + e);
                }
            }, activity.getMainExecutor());
        });
    }

    /** Stops the camera and forgets what it saw. */
    public static void stop() {
        new Handler(Looper.getMainLooper()).post(() -> {
            if (provider != null) provider.unbindAll();
            if (owner != null) owner.destroy();
            if (reader != null) reader.close();
            if (worker != null) worker.shutdown();
            provider = null;
            owner = null;
            reader = null;
            worker = null;
            synchronized (LOCK) {
                latestFrame = null;
                latestCode = null;
            }
        });
    }

    /** The newest frame since the last call, or null: width and height as two big-endian ints, then RGBA. */
    public static byte[] frame() {
        synchronized (LOCK) {
            byte[] frame = latestFrame;
            latestFrame = null;
            return frame;
        }
    }

    /** The text of a QR code read since the last call, or null. */
    public static String code() {
        synchronized (LOCK) {
            String code = latestCode;
            latestCode = null;
            return code;
        }
    }

    private static void analyze(@NonNull ImageProxy image) {
        int rotation = image.getImageInfo().getRotationDegrees();
        try {
            Bitmap upright = upright(image, rotation);
            byte[] frame = pack(upright);
            synchronized (LOCK) {
                latestFrame = frame;
            }
            BarcodeScanner current = reader;
            if (current == null) {
                image.close();
                return;
            }
            current.process(InputImage.fromBitmap(upright, 0))
                    .addOnSuccessListener(codes -> {
                        for (Barcode code : codes) {
                            String text = code.getRawValue();
                            if (text != null) {
                                synchronized (LOCK) {
                                    latestCode = text;
                                }
                                break;
                            }
                        }
                    })
                    .addOnCompleteListener(done -> image.close());
        } catch (Exception e) {
            Log.e(TAG, "scanner: " + e);
            image.close();
        }
    }

    /** The frame as a bitmap, turned upright and scaled so its long side is FRAME_LONG_SIDE. */
    private static Bitmap upright(ImageProxy image, int rotation) {
        ImageProxy.PlaneProxy plane = image.getPlanes()[0];
        int width = image.getWidth();
        int height = image.getHeight();
        int rowPixels = plane.getRowStride() / plane.getPixelStride();
        Bitmap raw = Bitmap.createBitmap(rowPixels, height, Bitmap.Config.ARGB_8888);
        ByteBuffer buffer = plane.getBuffer();
        buffer.rewind();
        raw.copyPixelsFromBuffer(buffer);
        float scale = Math.min(1f, (float) FRAME_LONG_SIDE / Math.max(width, height));
        Matrix matrix = new Matrix();
        matrix.postScale(scale, scale);
        matrix.postRotate(rotation);
        Bitmap turned = Bitmap.createBitmap(raw, 0, 0, width, height, matrix, true);
        if (turned != raw) raw.recycle();
        return turned;
    }

    private static byte[] pack(Bitmap bitmap) {
        int width = bitmap.getWidth();
        int height = bitmap.getHeight();
        ByteBuffer out = ByteBuffer.allocate(8 + width * height * 4);
        out.putInt(width).putInt(height);
        bitmap.copyPixelsToBuffer(out);
        return out.array();
    }

    /** A lifecycle for CameraX: GPUI's NativeActivity isn't a LifecycleOwner. */
    private static final class Owner implements LifecycleOwner {
        private final LifecycleRegistry registry = new LifecycleRegistry(this);

        Owner() {
            registry.setCurrentState(Lifecycle.State.CREATED);
        }

        void resume() {
            registry.setCurrentState(Lifecycle.State.RESUMED);
        }

        void destroy() {
            registry.setCurrentState(Lifecycle.State.DESTROYED);
        }

        @NonNull
        @Override
        public Lifecycle getLifecycle() {
            return registry;
        }
    }
}
