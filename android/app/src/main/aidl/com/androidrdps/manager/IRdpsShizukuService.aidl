package com.androidrdps.manager;

interface IRdpsShizukuService {
    void destroy() = 16777114;
    String execRdpsd(String rdpsdSrcPath, in byte[] helperDexBytes, in String[] args, String stdinText) = 1;
}
