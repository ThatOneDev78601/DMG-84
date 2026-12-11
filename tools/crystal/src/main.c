// Standalone transport test. Never opens a game or save.
#include <tice.h>
#include <time.h>
#include <stdio.h>
#include "linklib.h"

static uint8_t peer, tx[8], rx[64];
static size_t sent, got;
static void line(const char *s) { os_PutStrFull(s); os_NewLine(); }
static uint8_t check(const uint8_t *p) {
    uint8_t c=0;
    for(int i=0;i<7;i++){
        c^=p[i];
        for(int j=0;j<8;j++) c=(c<<1)^((c&128)?7:0);
    }
    return c;
}
static void frame(uint8_t kind,unsigned seq,uint8_t side,uint8_t value){
    tx[0]='C'; tx[1]=1; tx[2]=kind; tx[3]=seq; tx[4]=seq>>8;
    tx[5]=side; tx[6]=value; tx[7]=check(tx);
}
static bool wait_io(bool read,bool write){
    clock_t start=clock();
    if(read){got=sizeof(rx);if(!link_QueueRead(peer,rx,&got))return false;}
    if(write){sent=sizeof(tx);if(!link_QueueWrite(peer,tx,&sent))return false;}
    while(link_Poll()){
        if(os_GetCSC()==sk_Clear || clock()-start>30*CLOCKS_PER_SEC)return false;
    }
    return link_Ready() && (!write || sent==8) && (!read ||
        (got==8 && rx[0]=='C' && rx[1]==1 && rx[7]==check(rx)));
}
static bool test(void){
    const link_devices_t *d;
    line("Waiting for link");
    line("CLEAR cancels");
    do{
        d=link_Devices();
        if(!link_Ready() || os_GetCSC()==sk_Clear)return false;
    }while(!d->count);
    peer=d->ids[0];
    uint8_t side=0;
    if(link_IsHost()){
        frame(1,0,1,0);
        if(!wait_io(false,true))return false;
    }else{
        if(!wait_io(true,false) || rx[2]!=1 || rx[3] || rx[4] || rx[5]>1 || rx[6])return false;
        side=rx[5];
    }
    line("Testing 1024 bytes");
    for(unsigned i=0;i<1024;i++){
        uint8_t v=(i*73u)^(i>>8);
        frame(2,i,side,v^(side?255:0));
        if(!wait_io(true,true) || rx[2]!=2 || rx[3]!=tx[3] || rx[4]!=tx[4] ||
           rx[5]!=(side^1) || rx[6]!=(uint8_t)(tx[6]^255))return false;
    }
    frame(3,1024,side,0);
    return wait_io(true,true) && rx[2]==3 && !rx[3] && rx[4]==4 && rx[5]==(side^1) && !rx[6];
}
int main(void){
    os_ClrHome();
    line("Crystal USB test 1");
    line(test()?"PASS both ways":"Stopped or USB error");
    line("CLEAR to exit");
    got = sizeof(rx);
    bool exit_queued = link_Ready() && link_QueueRead(peer, rx, &got);
    while(os_GetCSC()!=sk_Clear){
        link_Poll();
        if(exit_queued && got!=LINK_PENDING){
            if(got==8 && rx[0]=='C' && rx[1]==1 && rx[2]==4 && rx[7]==check(rx)) break;
            got = sizeof(rx);
            exit_queued = link_Ready() && link_QueueRead(peer, rx, &got);
        }
    }
    return 0;
}

