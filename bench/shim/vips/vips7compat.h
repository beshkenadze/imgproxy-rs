/* Homebrew builds libvips without the deprecated layer, so <vips/vips7compat.h>
 * is not installed. imgproxy includes it only for the names below, copied
 * verbatim from libvips v8.19.0 libvips/include/vips/almostdeprecated.h.
 */
#ifndef IMGPROXY_BENCH_VIPS7COMPAT_SHIM_H
#define IMGPROXY_BENCH_VIPS7COMPAT_SHIM_H

#define VipsSaveable VipsForeignSaveable

#define VIPS_SAVEABLE_ANY VIPS_FOREIGN_SAVEABLE_ANY
#define VIPS_SAVEABLE_MONO VIPS_FOREIGN_SAVEABLE_MONO
#define VIPS_SAVEABLE_RGB \
	(VIPS_FOREIGN_SAVEABLE_MONO | VIPS_FOREIGN_SAVEABLE_RGB)
#define VIPS_SAVEABLE_RGBA \
	(VIPS_FOREIGN_SAVEABLE_MONO | \
	 VIPS_FOREIGN_SAVEABLE_RGB | \
	 VIPS_FOREIGN_SAVEABLE_ALPHA)
#define VIPS_SAVEABLE_RGBA_ONLY \
	(VIPS_FOREIGN_SAVEABLE_RGB | VIPS_FOREIGN_SAVEABLE_ALPHA)
#define VIPS_SAVEABLE_RGB_CMYK \
	(VIPS_FOREIGN_SAVEABLE_MONO | \
	 VIPS_FOREIGN_SAVEABLE_RGB | \
	 VIPS_FOREIGN_SAVEABLE_CMYK)
#define VIPS_SAVEABLE_LAST (99)

#endif
