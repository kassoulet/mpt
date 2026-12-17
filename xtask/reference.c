/* Minimal libopenmpt reference renderer for the parity tests.
 *
 * usage: reference <module> <out.raw> <filter_taps>
 *        reference --version
 *
 * Renders subsong 0 once at 48 kHz stereo float, with volume ramping off and
 * full stereo separation, so the only difference from our player should be
 * the mixer level and the resampler kernel. The parity corpus is pinned to
 * libopenmpt 0.6.9; --version reports the library that is actually linked.
 */
#include <libopenmpt/libopenmpt.h>

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define BLOCK 4096

int main(int argc, char **argv)
{
	if(argc == 2 && strcmp(argv[1], "--version") == 0)
	{
		const char *version = openmpt_get_string("library_version");
		if(!version)
		{
			fprintf(stderr, "libopenmpt version unavailable\n");
			return 1;
		}
		printf("%s\n", version);
		return 0;
	}
	if(argc < 4)
	{
		fprintf(stderr, "usage: %s <module> <out.raw> <filter_taps>\n", argv[0]);
		return 2;
	}
	FILE *in = fopen(argv[1], "rb");
	if(!in)
	{
		perror(argv[1]);
		return 1;
	}
	fseek(in, 0, SEEK_END);
	long size = ftell(in);
	fseek(in, 0, SEEK_SET);
	void *data = malloc((size_t)size);
	if(!data || fread(data, 1, (size_t)size, in) != (size_t)size)
	{
		fprintf(stderr, "%s: read failed\n", argv[1]);
		return 1;
	}
	fclose(in);

	int err = 0;
	const char *msg = NULL;
	openmpt_module *mod = openmpt_module_create_from_memory2(data, (size_t)size, NULL, NULL, NULL, NULL, &err, &msg, NULL);
	free(data);
	if(!mod)
	{
		fprintf(stderr, "load failed: %s\n", msg ? msg : "unknown error");
		return 1;
	}
	openmpt_module_select_subsong(mod, 0);
	openmpt_module_set_repeat_count(mod, 0);
	openmpt_module_set_render_param(mod, OPENMPT_MODULE_RENDER_INTERPOLATIONFILTER_LENGTH, atoi(argv[3]));
	openmpt_module_set_render_param(mod, OPENMPT_MODULE_RENDER_STEREOSEPARATION_PERCENT, 100);
	openmpt_module_set_render_param(mod, OPENMPT_MODULE_RENDER_VOLUMERAMPING_STRENGTH, 0);

	FILE *out = fopen(argv[2], "wb");
	if(!out)
	{
		perror(argv[2]);
		openmpt_module_destroy(mod);
		return 1;
	}
	float left[BLOCK], right[BLOCK];
	size_t got;
	while((got = openmpt_module_read_float_stereo(mod, 48000, BLOCK, left, right)) > 0)
	{
		for(size_t i = 0; i < got; i++)
		{
			fwrite(&left[i], sizeof(float), 1, out);
			fwrite(&right[i], sizeof(float), 1, out);
		}
	}
	fclose(out);
	openmpt_module_destroy(mod);
	return 0;
}
